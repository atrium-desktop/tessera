//! Reusable mock desktop host powering standalone chrome previews.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use tessera_design::Design;
use tessera_desktop::app::{ApplicationTarget, Entry};
use tessera_desktop::dock::DockPosition;
use tessera_desktop::notify::{Notification, NotificationQueue};
use tessera_desktop::power::PowerStatus;
use tessera_desktop::settings::{Contrast, SettingsAction, SettingsSnapshot};
use tessera_desktop::system::{
    AudioInput, AudioInputKind, AudioOutput, AudioOutputKind, BatteryStatus, BatteryTime,
    BluetoothDevice, BluetoothKind, BluetoothLinkState, NetworkState, SystemAction, SystemStatus,
    WifiLinkState, WifiNetwork, WifiSecurity,
};
use tessera_desktop::window::{SpaceUse, Window, WindowId};
use tessera_desktop::workspace::{
    OutputId, OutputSnapshot, WorkspaceEntry, WorkspaceId, WorkspaceSnapshot,
};
use tessera_shell::{AppCatalog, PinAction, Shell};

/// A mock desktop + shell host shared by standalone component previews.
///
/// Feeds realistic system state, windows, notifications, and app catalog into
/// the real [`Shell`], and closes the feedback loop by applying emitted
/// [`SystemAction`]s and [`SettingsAction`]s back onto the mock state so every
/// control feels genuinely alive without running the compositor or daemons.
pub struct HostState {
    pub shell: Shell,
    pub notifications: Arc<Mutex<NotificationQueue>>,
    pub status: SystemStatus,
    pub settings: SettingsSnapshot,
    pub catalog: AppCatalog,
    pub windows: Vec<Window>,
    pub space_use: SpaceUse,
    pub workspace: u64,
    pub dark: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub scale: f32,
    pub dirty: bool,
    started_at: Instant,
    next_window_id: u64,
    next_notif_seq: usize,
}

impl HostState {
    /// Create a headless mock host (for offline `--png` exports and unit tests).
    pub fn new(dark: bool, scale: f32) -> Result<Self, String> {
        let shell = Shell::headless().map_err(|e| format!("shell init: {e}"))?;
        Ok(Self::from_shell(shell, dark, scale))
    }

    /// Create a GPU-backed mock host bound to the caller's live `optics_gfx_device`.
    ///
    /// # Safety
    /// `device` must be a valid, non-null `optics_gfx_device` pointer that outlives
    /// the returned `HostState`.
    pub unsafe fn with_device(
        device: *mut std::ffi::c_void,
        dark: bool,
        scale: f32,
    ) -> Result<Self, String> {
        // SAFETY: caller upholds live GPU device lifetime contract.
        let shell = unsafe { Shell::new(device) }.map_err(|e| format!("shell gpu init: {e}"))?;
        Ok(Self::from_shell(shell, dark, scale))
    }

    fn from_shell(mut shell: Shell, dark: bool, scale: f32) -> Self {
        shell.set_scale(scale);

        let notifications = Arc::new(Mutex::new(NotificationQueue::new(3_600_000)));
        let status = default_mock_status();
        let catalog = default_mock_catalog(DockPosition::Bottom);
        let windows = default_mock_windows();
        let settings = SettingsSnapshot::default();

        let mut host = Self {
            shell,
            notifications,
            status,
            settings,
            catalog,
            windows,
            space_use: SpaceUse::default(),
            workspace: 2,
            dark,
            high_contrast: false,
            reduced_motion: false,
            scale,
            dirty: true,
            started_at: Instant::now(),
            next_window_id: 100,
            next_notif_seq: 0,
        };
        host.sync_all();
        host
    }

    #[must_use]
    pub fn design(&self) -> Design {
        let base = if self.dark {
            Design::dark()
        } else {
            Design::light()
        };
        if self.high_contrast {
            base.with_contrast(Contrast::High)
        } else {
            base
        }
    }

    #[must_use]
    pub fn backdrop_rgba(&self) -> [u8; 4] {
        if self.dark {
            [20, 24, 33, 255]
        } else {
            [220, 227, 238, 255]
        }
    }

    #[must_use]
    pub fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.shell.set_scale(scale);
        self.dirty = true;
    }

    #[must_use]
    pub fn workspaces_snapshot(&self) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            outputs: vec![OutputSnapshot {
                id: OutputId(1),
                connector: "eDP-1".into(),
                current: Some(WorkspaceId(self.workspace)),
                workspaces: (1..=3)
                    .map(|id| WorkspaceEntry {
                        id: WorkspaceId(id),
                        label: None,
                        tiled: false,
                        toplevels: Vec::new(),
                    })
                    .collect(),
            }],
        }
    }

    /// Push all mock state snapshots into `self.shell`.
    pub fn sync_all(&mut self) {
        self.shell.set_design(self.design());
        self.shell.set_reduced_motion(self.reduced_motion);
        self.shell.set_system_status(self.status.clone());
        self.shell.set_settings(self.settings.clone());
        self.shell.set_workspaces(self.workspaces_snapshot());
        self.shell.set_app_catalog(self.catalog.clone());
        self.shell.set_windows(self.windows.clone(), true, true);
        self.shell.set_all_windows(self.windows.clone(), true, true);
        self.shell.set_space_use(self.space_use);
        self.dirty = true;
    }

    pub fn sync_status(&mut self) {
        self.shell.set_system_status(self.status.clone());
        self.dirty = true;
    }

    pub fn sync_design(&mut self) {
        self.shell.set_design(self.design());
        self.shell.set_reduced_motion(self.reduced_motion);
        self.dirty = true;
    }

    pub fn sync_windows(&mut self) {
        self.shell.set_windows(self.windows.clone(), true, true);
        self.shell.set_all_windows(self.windows.clone(), true, true);
        self.shell.set_space_use(self.space_use);
        self.dirty = true;
    }

    pub fn sync_catalog(&mut self) {
        self.shell.set_app_catalog(self.catalog.clone());
        self.dirty = true;
    }

    pub fn sync_workspaces(&mut self) {
        self.shell.set_workspaces(self.workspaces_snapshot());
        self.dirty = true;
    }

    /// Post a realistic sample notification into both `NotificationQueue` and `Shell`.
    pub fn post_sample_notification(&mut self) -> Notification {
        const SAMPLES: &[(&str, &str, &str)] = &[
            (
                "Calendar",
                "Design review starts in 10 minutes — Studio B",
                "org.tessera.Calendar",
            ),
            (
                "Cargo Build",
                "Finished `dev` profile in 1.42s — 0 warnings",
                "org.tessera.Terminal",
            ),
            (
                "Messages",
                "Alex: The new battery charging indicator looks crisp!",
                "org.tessera.Chat",
            ),
            (
                "System Update",
                "3 packages ready to install on next restart",
                "com.hihusky.Tessera.Settings",
            ),
        ];
        let (summary, body, app_id) = SAMPLES[self.next_notif_seq % SAMPLES.len()];
        self.next_notif_seq += 1;
        self.post_notification(summary, body, Some(app_id.to_string()))
    }

    pub fn post_notification(
        &mut self,
        summary: &str,
        body: &str,
        app_id: Option<String>,
    ) -> Notification {
        let now_ms = self.now_ms();
        let notif = if let Ok(mut q) = self.notifications.lock() {
            q.push(summary, body, app_id, now_ms)
        } else {
            Notification {
                id: 1,
                summary: summary.into(),
                body: body.into(),
                app_id,
                external_id: None,
                at_ms: now_ms,
            }
        };
        self.shell.post_notification(&notif);
        self.dirty = true;
        notif
    }

    pub fn clear_notifications(&mut self) {
        if let Ok(mut q) = self.notifications.lock() {
            let ids: Vec<u64> = q.recent().iter().map(|n| n.id).collect();
            for id in ids {
                q.dismiss(id);
            }
        }
        self.shell.mark_dirty();
        self.dirty = true;
    }

    pub fn spawn_mock_window(&mut self, app_id: &str, title: &str) {
        let id = self.next_window_id;
        self.next_window_id += 1;
        let mut w = Window::new(WindowId(id));
        w.app_id = Some(app_id.to_string());
        w.title = Some(title.to_string());
        self.windows.push(w);
        self.sync_windows();
    }

    /// Apply pin mutations back onto `self.catalog` and push to `self.shell`.
    pub fn apply_pin_actions(&mut self, actions: &[PinAction]) {
        let mut changed = false;
        for pin in actions {
            match pin {
                PinAction::Pin(id) => {
                    if !self.catalog.pinned.iter().any(|e| &e.id == id)
                        && let Some(entry) = self.catalog.apps.iter().find(|e| &e.id == id).cloned()
                    {
                        self.catalog.pinned.push(entry);
                        changed = true;
                    }
                }
                PinAction::Unpin(id) => {
                    let before = self.catalog.pinned.len();
                    self.catalog.pinned.retain(|e| &e.id != id);
                    changed |= self.catalog.pinned.len() != before;
                }
            }
        }
        if changed {
            self.sync_catalog();
        }
    }

    /// Apply a dock reorder back onto `self.catalog`.
    pub fn apply_dock_reorder(&mut self, order: &[String]) {
        let mut reordered = Vec::with_capacity(order.len());
        for id in order {
            if let Some(entry) = self.catalog.pinned.iter().find(|e| &e.id == id).cloned() {
                reordered.push(entry);
            }
        }
        if !reordered.is_empty() {
            self.catalog.pinned = reordered;
            self.sync_catalog();
        }
    }

    /// Consume cross-cutting actions emitted by real shell components and feed
    /// their effects straight back into the mock state.
    pub fn drain_common_actions(&mut self) {
        let mut status_changed = false;
        let mut settings_changed = false;

        for action in self.shell.take_system_actions() {
            match action {
                SystemAction::ToggleMute => {
                    self.status.muted = !self.status.muted;
                    status_changed = true;
                }
                SystemAction::SetVolume { level } => {
                    self.status.volume = Some(level.min(100));
                    self.status.muted = false;
                    status_changed = true;
                }
                SystemAction::StepVolume { delta } => {
                    let cur = i16::from(self.status.volume.unwrap_or(50));
                    let next = (cur + i16::from(delta)).clamp(0, 100) as u8;
                    self.status.volume = Some(next);
                    status_changed = true;
                }
                SystemAction::SetAudioOutput { name } => {
                    for out in &mut self.status.audio_outputs {
                        out.is_default = out.name == name;
                    }
                    status_changed = true;
                }
                SystemAction::SetAudioInput { name } => {
                    for inp in &mut self.status.audio_inputs {
                        inp.is_default = inp.name == name;
                    }
                    status_changed = true;
                }
                SystemAction::SetMicrophoneVolume { level } => {
                    self.status.microphone_volume = Some(level.min(100));
                    self.status.microphone_muted = false;
                    status_changed = true;
                }
                SystemAction::ToggleMicrophoneMute => {
                    self.status.microphone_muted = !self.status.microphone_muted;
                    status_changed = true;
                }
                SystemAction::SetBrightness { level } => {
                    self.status.brightness = Some(level.min(100));
                    status_changed = true;
                }
                SystemAction::SetKeyboardBrightness { level } => {
                    self.status.kbd_brightness = Some(level.min(100));
                    status_changed = true;
                }
                SystemAction::StepKeyboardBrightness => {
                    let next = match self.status.kbd_brightness.unwrap_or(0) {
                        0 => 33,
                        1..=50 => 67,
                        51..=85 => 100,
                        _ => 0,
                    };
                    self.status.kbd_brightness = Some(next);
                    status_changed = true;
                }
                SystemAction::SetWifi { enabled } => {
                    self.status.wifi_enabled = Some(enabled);
                    self.status.wifi_state = if enabled {
                        WifiLinkState::Connected
                    } else {
                        WifiLinkState::Disabled
                    };
                    self.status.network = if enabled {
                        NetworkState::Wifi
                    } else {
                        NetworkState::Offline
                    };
                    status_changed = true;
                }
                SystemAction::ConnectWifi { ssid, .. } => {
                    self.status.wifi_enabled = Some(true);
                    self.status.wifi_state = WifiLinkState::Connected;
                    self.status.network = NetworkState::Wifi;
                    self.status.wifi_ssid = Some(ssid.clone());
                    for net in &mut self.status.wifi_networks {
                        net.is_connected = net.ssid == ssid;
                        if net.is_connected {
                            net.is_saved = true;
                        }
                    }
                    status_changed = true;
                }
                SystemAction::DisconnectWifi => {
                    self.status.wifi_state = WifiLinkState::Disconnected;
                    self.status.wifi_ssid = None;
                    for net in &mut self.status.wifi_networks {
                        net.is_connected = false;
                    }
                    status_changed = true;
                }
                SystemAction::SetBluetooth { enabled } => {
                    self.status.bluetooth_enabled = Some(enabled);
                    self.status.bluetooth_state = if enabled {
                        BluetoothLinkState::Connected
                    } else {
                        BluetoothLinkState::Disabled
                    };
                    status_changed = true;
                }
                SystemAction::ConnectBluetooth { address } => {
                    for dev in &mut self.status.bluetooth_devices {
                        if dev.address == address {
                            dev.connected = true;
                            dev.paired = true;
                        }
                    }
                    status_changed = true;
                }
                SystemAction::DisconnectBluetooth { address } => {
                    for dev in &mut self.status.bluetooth_devices {
                        if dev.address == address {
                            dev.connected = false;
                        }
                    }
                    status_changed = true;
                }
                SystemAction::SetDoNotDisturb { enabled } => {
                    self.status.do_not_disturb = enabled;
                    if let Ok(mut q) = self.notifications.lock() {
                        q.set_do_not_disturb(enabled);
                    }
                    status_changed = true;
                }
                SystemAction::SetPowerProfile { name } => {
                    self.status.power_profile.name = name;
                    status_changed = true;
                }
                _ => {}
            }
        }

        for (_, action) in self.shell.take_settings_actions() {
            if let SettingsAction::SetDesktopPreferences { preferences } = action {
                self.dark = !matches!(
                    preferences.color_scheme,
                    tessera_desktop::settings::ColorScheme::Light
                );
                self.settings.preferences = preferences;
                self.sync_design();
                settings_changed = true;
            }
        }

        if let Some(entry) = self.shell.take_spawn() {
            self.spawn_mock_window(&entry.id, &entry.name);
        }
        let _ = self.shell.take_clicked_window();
        let _ = self.shell.take_window_actions();
        let _ = self.shell.take_open_builtin();
        let _ = self.shell.take_clipboard_copy();
        let _ = self.shell.take_lock();
        let _ = self.shell.take_scene_changed();

        for id in self.shell.take_dismissed_notifications() {
            if let Ok(mut q) = self.notifications.lock() {
                q.dismiss(id);
            }
            self.dirty = true;
        }

        if status_changed {
            self.sync_status();
        }
        if settings_changed {
            self.shell.set_settings(self.settings.clone());
            self.dirty = true;
        }
    }
}

/// Realistic mock system status shared across previews.
#[must_use]
pub fn default_mock_status() -> SystemStatus {
    SystemStatus {
        volume: Some(68),
        muted: false,
        audio_outputs: vec![
            AudioOutput {
                name: "alsa_output.pci-builtin.analog-stereo".into(),
                description: "Built-in Speakers".into(),
                kind: AudioOutputKind::Speaker,
                is_default: false,
            },
            AudioOutput {
                name: "bluez_output.AA_BB_CC_DD_EE_FF.a2dp-sink".into(),
                description: "Studio Headphones".into(),
                kind: AudioOutputKind::Bluetooth,
                is_default: true,
            },
        ],
        audio_inputs: vec![AudioInput {
            name: "alsa_input.pci-builtin.analog-stereo".into(),
            description: "Built-in Microphone".into(),
            kind: AudioInputKind::BuiltIn,
            is_default: true,
        }],
        microphone_volume: Some(80),
        microphone_muted: false,
        microphone_active: false,
        network: NetworkState::Wifi,
        network_interface: "wlan0".into(),
        wifi_ssid: Some("Studio-5G".into()),
        wifi_enabled: Some(true),
        wifi_state: WifiLinkState::Connected,
        wifi_networks: vec![
            WifiNetwork {
                ssid: "Studio-5G".into(),
                signal_bars: 4,
                security: WifiSecurity::WpaPsk,
                is_connected: true,
                is_saved: true,
                auto_connect: true,
                frequency_mhz: Some(5180),
            },
            WifiNetwork {
                ssid: "Tessera-Lab".into(),
                signal_bars: 3,
                security: WifiSecurity::WpaPsk,
                is_connected: false,
                is_saved: true,
                auto_connect: false,
                frequency_mhz: Some(5240),
            },
            WifiNetwork {
                ssid: "Cafe-Guest".into(),
                signal_bars: 2,
                security: WifiSecurity::Open,
                is_connected: false,
                is_saved: false,
                auto_connect: false,
                frequency_mhz: Some(2437),
            },
        ],
        bluetooth_enabled: Some(true),
        bluetooth_state: BluetoothLinkState::Connected,
        bluetooth_devices: vec![
            BluetoothDevice {
                address: "AA:BB:CC:DD:EE:FF".into(),
                name: "Studio Headphones".into(),
                kind: BluetoothKind::Audio,
                connected: true,
                paired: true,
                trusted: true,
            },
            BluetoothDevice {
                address: "11:22:33:44:55:66".into(),
                name: "Keychron K3".into(),
                kind: BluetoothKind::Input,
                connected: true,
                paired: true,
                trusted: true,
            },
            BluetoothDevice {
                address: "77:88:99:AA:BB:CC".into(),
                name: "MX Master 3S".into(),
                kind: BluetoothKind::Input,
                connected: false,
                paired: true,
                trusted: false,
            },
        ],
        battery: Some(BatteryStatus {
            percent: 64,
            charging: true,
            time: BatteryTime::Minutes(42),
        }),
        brightness: Some(74),
        kbd_brightness: Some(67),
        kbd_brightness_levels: Some(4),
        do_not_disturb: false,
        power_profile: PowerStatus {
            name: "balanced".into(),
            available: vec![
                "power-saver".into(),
                "balanced".into(),
                "performance".into(),
            ],
            ..PowerStatus::default()
        },
        ..SystemStatus::default()
    }
}

#[must_use]
pub fn mock_entry(id: &str, name: &str) -> Entry {
    Entry {
        id: id.to_string(),
        name: name.to_string(),
        exec: Some(id.to_string()),
        icon: Some(id.to_string()),
        startup_wm_class: Some(id.to_string()),
        target: ApplicationTarget::External,
        ..Entry::default()
    }
}

#[must_use]
pub fn default_mock_catalog(position: DockPosition) -> AppCatalog {
    let apps = vec![
        mock_entry("org.tessera.Terminal", "Terminal"),
        mock_entry("org.tessera.Browser", "Browser"),
        mock_entry("org.tessera.Files", "Files"),
        mock_entry("org.tessera.Code", "Code"),
        mock_entry("org.tessera.Music", "Music"),
        mock_entry("com.hihusky.Tessera.Settings", "Settings"),
    ];
    AppCatalog {
        pinned: apps.clone(),
        apps,
        icons: Default::default(),
        position,
    }
}

#[must_use]
pub fn default_mock_windows() -> Vec<Window> {
    let specs = [
        (1, "org.tessera.Terminal", "zsh — ~/projects/tessera"),
        (2, "org.tessera.Browser", "Tessera Docs — Browser"),
        (3, "org.tessera.Code", "skylight.rs — Code"),
    ];
    specs
        .into_iter()
        .map(|(id, app_id, title)| {
            let mut w = Window::new(WindowId(id));
            w.app_id = Some(app_id.to_string());
            w.title = Some(title.to_string());
            w
        })
        .collect()
}
