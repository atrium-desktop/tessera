use super::*;
use crate::host_system::HostSystem;
use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::sync::{Arc, mpsc};
use tessera_desktop::system::{SystemAction, SystemStatus};
use tessera_protocol::Origin;

const MIRACAST_DISABLED_ERROR: &str =
    "Miracast casting is not enabled in this build (compile with `--features miracast`)";

/// Publish one normalized live-system snapshot to in-process chrome and IPC.
pub(super) fn publish_system_status_parts(
    status: &tessera_desktop::system::SystemStatus,
    shell: &mut tessera_shell::Shell,
    live: &std::sync::Arc<LiveState>,
    ipc: &Option<tessera_ipc::Server>,
) {
    shell.set_system_status(status.clone());
    live.set_system_status(status.clone());
    if let Some(ipc) = ipc {
        ipc.broadcast(tessera_protocol::Event::SystemStatusChanged);
    }
}

/// The description of the output that became default between two snapshots, when
/// one did (ADR-0215).
///
/// Only a *transition* counts. The first snapshot after a device appears, or a
/// snapshot that merely re-lists the same default, is not a switch and raises no
/// reading. This is also why the reading lives on the observation path rather
/// than on dispatch: it can only be computed once the machine has answered.
pub(super) fn audio_output_default_change(
    before: &tessera_desktop::system::SystemStatus,
    after: &tessera_desktop::system::SystemStatus,
) -> Option<String> {
    let current = after
        .audio_outputs
        .iter()
        .find(|output| output.is_default)?;
    let previous = before.audio_outputs.iter().find(|output| output.is_default);
    // A first observation (no previous default at all) is not a user-visible
    // switch: nothing moved, the list simply arrived.
    let previous = previous?;
    (previous.name != current.name).then(|| current.description.clone())
}

/// Whether `name` may be forwarded to the sound server, given the last observed
/// inventory of either direction (ADR-0215, ADR-0216).
///
/// Split from the action handler so the rule is asserted against the code the
/// runtime actually runs. The rule exists because the sound server does *not*
/// reject an unresolvable name: `pw-metadata` exits 0, and WirePlumber persists
/// the garbage as the stored default, evicting the user's real preference. Since
/// the write cannot be validated after the fact, it is validated before the
/// spawn.
///
/// Generic over the direction so sinks and sources obey one rule: an empty
/// inventory means no server answered, and a name outside the inventory is
/// refused whether it names an output or an input.
pub(super) fn audio_node_observed<T: tessera_desktop::system::AudioNode>(
    inventory: &[T],
    name: &str,
) -> bool {
    !inventory.is_empty() && inventory.iter().any(|node| node.node_name() == name)
}

/// Merge the network service's reading into the live system status.
///
/// The service is authoritative for Wi-Fi and for the primary link while it
/// answers. When it does not, only the wireless fields are cleared: the host's
/// sysfs probe remains the coarse fallback for `network`/`network_interface`
/// so a machine without Kestrel or NetworkManager still shows a wired link.
pub(super) fn apply_network_snapshot(
    status: &mut tessera_desktop::system::SystemStatus,
    snapshot: &tessera_network::NetworkSnapshot,
) {
    if !snapshot.available {
        status.wifi_enabled = None;
        status.wifi_ssid = None;
        status.wifi_state = tessera_desktop::system::WifiLinkState::Disconnected;
        status.wifi_networks.clear();
        return;
    }
    status.wifi_enabled = snapshot.wifi_enabled;
    status.wifi_state = snapshot.wifi_state;
    status.wifi_ssid = snapshot.wifi_ssid.clone();
    status.wifi_networks = snapshot.wifi_networks.clone();
    if snapshot.network_authoritative {
        status.network = snapshot.network;
        status.network_interface = snapshot.network_interface.clone();
    }
}

/// Host service mutations run on one FIFO lane, separate from observation
/// probes and display state. Only the frame owner publishes results.
pub(super) struct HostActions {
    jobs: mpsc::SyncSender<(SystemAction, SystemStatus)>,
    results: mpsc::Receiver<Result<(HostUpdate, std::time::Instant), String>>,
    queued: VecDeque<HostActionRequest>,
    pending: Option<HostActionRequest>,
    wake: Arc<OwnedFd>,
}

pub(super) struct HostActionRequest {
    pub action: SystemAction,
    pub origin: Option<Origin>,
    pub reply: Option<MutationReply<()>>,
    pub show_osd: bool,
}

const HOST_ACTION_CAPACITY: usize = 32;

enum HostUpdate {
    Volume { level: u8, unmute: bool },
    Mute(bool),
    MicrophoneVolume(u8),
    MicrophoneMute(bool),
    Brightness(u8),
    KeyboardBrightness(u8),
    None,
}

impl HostUpdate {
    // The shell client submits ordinary IPC controls. Authenticated actor
    // commands and internal reconciliation never preview a volume.
    fn volume_feedback(&self, status: &SystemStatus, origin: Option<&Origin>) -> bool {
        if !matches!(
            origin,
            Some(Origin::Chrome | Origin::Keybinding | Origin::Gesture | Origin::Ipc { .. })
        ) {
            return false;
        }
        match self {
            Self::Volume { level, unmute } => {
                status.volume != Some(*level) || (*unmute && status.muted)
            }
            Self::Mute(false) => status.muted,
            _ => false,
        }
    }

    fn publish(self, status: &mut SystemStatus) {
        match self {
            Self::Volume { level, unmute } => {
                status.volume = Some(level);
                if unmute {
                    status.muted = false;
                }
            }
            Self::Mute(muted) => status.muted = muted,
            Self::MicrophoneVolume(level) => {
                status.microphone_volume = Some(level);
                status.microphone_muted = false;
            }
            Self::MicrophoneMute(muted) => status.microphone_muted = muted,
            Self::Brightness(level) => status.brightness = Some(level),
            Self::KeyboardBrightness(level) => status.kbd_brightness = Some(level),
            Self::None => {}
        }
    }
}

pub(super) fn action_uses_host_service(action: &SystemAction) -> bool {
    matches!(
        action,
        SystemAction::ToggleMute
            | SystemAction::StepVolume { .. }
            | SystemAction::SetVolume { .. }
            | SystemAction::SetAudioOutput { .. }
            | SystemAction::SetAudioProfile { .. }
            | SystemAction::SetAudioInput { .. }
            | SystemAction::SetMicrophoneVolume { .. }
            | SystemAction::ToggleMicrophoneMute
            | SystemAction::SetBrightness { .. }
            | SystemAction::SetKeyboardBrightness { .. }
            | SystemAction::StepKeyboardBrightness
            | SystemAction::Suspend
            | SystemAction::Reboot
            | SystemAction::PowerOff
    )
}

fn perform_host_action(
    host: &dyn HostSystem,
    status: &SystemStatus,
    action: SystemAction,
) -> Result<HostUpdate, String> {
    let update = match action {
        SystemAction::ToggleMute => {
            host.toggle_mute()?;
            HostUpdate::Mute(!status.muted)
        }
        SystemAction::StepVolume { delta } => {
            host.step_volume(delta)?;
            let level =
                (i16::from(status.volume.unwrap_or(0)) + i16::from(delta)).clamp(0, 100) as u8;
            HostUpdate::Volume {
                level,
                unmute: false,
            }
        }
        SystemAction::SetVolume { level } => {
            if status.volume == Some(level) && !status.muted {
                return Ok(HostUpdate::None);
            }
            host.set_volume(level)?;
            HostUpdate::Volume {
                level,
                unmute: true,
            }
        }
        SystemAction::SetAudioOutput { name } => {
            if status.audio_outputs.is_empty() {
                return Err("no audio outputs: no sound server answered".into());
            }
            if !audio_node_observed(&status.audio_outputs, &name) {
                return Err(format!(
                    "no audio output named {name}; it may have just appeared, retry after the next status probe"
                ));
            }
            host.set_audio_output(&name)?;
            HostUpdate::None
        }
        SystemAction::SetAudioProfile { device, profile } => {
            if status.audio_devices.is_empty() {
                return Err("no audio devices with selectable profiles".into());
            }
            let Some(card) = status.audio_devices.iter().find(|d| d.name == device) else {
                return Err(format!(
                    "no audio device named {device}; it may have just appeared, retry after the next status probe"
                ));
            };
            if !card.profiles.iter().any(|p| p.name == profile) {
                return Err(format!(
                    "no audio profile named {profile} on device {device}"
                ));
            }
            host.set_audio_profile(&device, &profile)?;
            HostUpdate::None
        }
        SystemAction::SetAudioInput { name } => {
            if status.audio_inputs.is_empty() {
                return Err("no audio inputs: no sound server answered".into());
            }
            if !audio_node_observed(&status.audio_inputs, &name) {
                return Err(format!(
                    "no audio input named {name}; it may have just appeared, retry after the next status probe"
                ));
            }
            host.set_audio_input(&name)?;
            HostUpdate::None
        }
        SystemAction::SetMicrophoneVolume { level } => {
            if status.microphone_volume == Some(level) && !status.microphone_muted {
                return Ok(HostUpdate::None);
            }
            host.set_microphone_volume(level)?;
            HostUpdate::MicrophoneVolume(level)
        }
        SystemAction::ToggleMicrophoneMute => {
            if status.audio_inputs.is_empty() && status.microphone_volume.is_none() {
                return Err("no microphone: no sound server answered".into());
            }
            host.toggle_microphone_mute()?;
            HostUpdate::MicrophoneMute(!status.microphone_muted)
        }
        SystemAction::SetBrightness { level } => {
            if status.brightness == Some(level) {
                return Ok(HostUpdate::None);
            }
            host.set_brightness(level)?;
            HostUpdate::Brightness(level)
        }
        SystemAction::SetKeyboardBrightness { level } => {
            if status.kbd_brightness == Some(level) {
                return Ok(HostUpdate::None);
            }
            host.set_keyboard_brightness(level)?;
            HostUpdate::KeyboardBrightness(level)
        }
        SystemAction::StepKeyboardBrightness => {
            let level = crate::host_system::next_keyboard_brightness(
                status.kbd_brightness,
                status.kbd_brightness_levels,
            );
            host.set_keyboard_brightness(level)?;
            HostUpdate::KeyboardBrightness(level)
        }
        SystemAction::Suspend => {
            host.suspend()?;
            HostUpdate::None
        }
        SystemAction::Reboot => {
            host.reboot()?;
            HostUpdate::None
        }
        SystemAction::PowerOff => {
            host.power_off()?;
            HostUpdate::None
        }
        _ => return Err("system action does not use a host service".into()),
    };
    Ok(update)
}

impl HostActions {
    pub(super) fn spawn(host: Arc<dyn HostSystem>, wake: Arc<OwnedFd>) -> std::io::Result<Self> {
        let (jobs, inbox) = mpsc::sync_channel(1);
        let (send_result, results) = mpsc::sync_channel(1);
        let worker_wake = Arc::clone(&wake);
        std::thread::Builder::new()
            .name("tessera-host-actions".into())
            .spawn(move || {
                super::sched::mark_background();
                while let Ok((action, status)) = inbox.recv() {
                    if send_result
                        .send(
                            perform_host_action(&*host, &status, action)
                                .map(|update| (update, std::time::Instant::now())),
                        )
                        .is_err()
                    {
                        break;
                    }
                    super::capture::signal_completion(&worker_wake);
                }
            })?;
        Ok(Self {
            jobs,
            results,
            queued: VecDeque::new(),
            pending: None,
            wake,
        })
    }

    /// Return an unqueued request when the bounded service lane is full.
    pub(super) fn enqueue(&mut self, request: HostActionRequest) -> Option<HostActionRequest> {
        if self.queued.len() >= HOST_ACTION_CAPACITY {
            return Some(request);
        }
        self.queued.push_back(request);
        super::capture::signal_completion(&self.wake);
        None
    }
}

impl CompositorRuntime<'_> {
    pub(super) fn advance_host_actions(&mut self) {
        if self.probes.host_actions.pending.is_some() {
            let result = match self.probes.host_actions.results.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err("host service worker stopped".into()),
            };
            if let Some(request) = self.probes.host_actions.pending.take() {
                self.finish_host_action(request, result);
                // A multi-step host command may have changed the machine
                // even when a later step failed.
                self.probes.status_refresh_tx.request_full();
            }
        }
        for _ in 0..super::frame_mailbox::PER_ITERATION {
            let Some(request) = self.probes.host_actions.queued.pop_front() else {
                return;
            };
            let refusal = if self.server.session_locked() || !self.host.is_active() {
                Some("session is locked or inactive".to_owned())
            } else if request.reply.as_ref().is_some_and(MutationReply::expired) {
                Some("host action expired before dispatch".to_owned())
            } else {
                request.action.validate().err().map(str::to_owned)
            };
            if let Some(reason) = refusal {
                self.finish_host_action(request, Err(reason));
                continue;
            }
            if self
                .probes
                .host_actions
                .jobs
                .try_send((request.action.clone(), self.probes.system_status.clone()))
                .is_err()
            {
                self.finish_host_action(request, Err("host service worker unavailable".into()));
                continue;
            }
            self.probes.host_actions.pending = Some(request);
            return;
        }
        if !self.probes.host_actions.queued.is_empty() {
            super::capture::signal_completion(&self.capture.capture_worker.wake_handle());
        }
    }

    pub(super) fn enqueue_host_action(&mut self, request: HostActionRequest) {
        if let Some(request) = self.probes.host_actions.enqueue(request) {
            self.finish_host_action(request, Err("host action queue is full".into()));
        }
    }

    fn finish_host_action(
        &mut self,
        request: HostActionRequest,
        result: Result<(HostUpdate, std::time::Instant), String>,
    ) {
        let result = result.map(|(update, completed_at)| {
            let adjusted =
                update.volume_feedback(&self.probes.system_status, request.origin.as_ref());
            update.publish(&mut self.probes.system_status);
            if adjusted {
                self.feedback_event(super::feedback::Event::VolumeAdjusted, completed_at);
            }
            publish_system_status_parts(
                &self.probes.system_status,
                &mut self.shell,
                &self.live,
                &self.ipc,
            );
            if request.show_osd
                && self.host.is_active()
                && !self.server.session_locked()
                && let Some(params) = osd_for_action(
                    &request.action,
                    &self.probes.system_status,
                    self.shell.localizer(),
                )
            {
                self.server
                    .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(params));
            }
            self.mark_compositor_chrome_dirty();
        });
        if let Some(origin) = request.origin {
            let effect = match &result {
                Ok(()) => tessera_protocol::Effect::Applied,
                Err(reason) => tessera_protocol::Effect::Refused {
                    reason: reason.clone(),
                },
            };
            journal_effect_and_broadcast(
                &self.journal,
                &self.ipc,
                self.start.elapsed().as_millis() as u64,
                origin,
                tessera_protocol::Command::System {
                    action: request.action,
                },
                effect,
            );
        } else if let Err(reason) = &result {
            log::warn!("system control: {reason}");
        }
        if let Some(reply) = request.reply {
            reply.send(result);
        }
    }
}

/// Apply one immediate system control through the authoritative runtime path.
///
/// Executes actions whose authority belongs to the compositor or whose
/// service handles already provide asynchronous dispatch.
pub(super) fn apply_system_action(
    server: &mut tessera_wayland::Server,
    host: &mut tessera_platform::host::Host,
    notifications: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    status: &mut tessera_desktop::system::SystemStatus,
    idle_process: &mut super::session::IdleProcess,
    network: &crate::network::NetworkHandle,
    bluetooth: &crate::bluetooth::BluetoothHandle,
    casting: &crate::casting::CastHandle,
    cast_video: Option<&tessera_desktop::cast::CastPreferences>,
    action: tessera_desktop::system::SystemAction,
) -> Result<(), String> {
    use tessera_desktop::system::SystemAction;

    action.validate().map_err(str::to_owned)?;
    validate_session_boundary(server.session_lock_confirmed(), &action)?;
    match action {
        SystemAction::SetWifi { enabled } => {
            network.set_enabled(enabled);
            status.wifi_enabled = Some(enabled);
            if !enabled {
                status.wifi_state = tessera_desktop::system::WifiLinkState::Disabled;
            }
        }
        SystemAction::ScanWifi => {
            network.request_scan();
            status.wifi_state = tessera_desktop::system::WifiLinkState::Scanning;
        }
        SystemAction::ConnectWifi { ssid, passphrase } => {
            network.connect(ssid, passphrase);
            status.wifi_state = tessera_desktop::system::WifiLinkState::Connecting;
        }
        SystemAction::DisconnectWifi => {
            network.disconnect();
            status.wifi_state = tessera_desktop::system::WifiLinkState::Disconnected;
            status.wifi_ssid = None;
        }
        SystemAction::ForgetWifi { ssid } => {
            network.forget(ssid.clone());
            if status.wifi_ssid.as_deref() == Some(&ssid) {
                status.wifi_state = tessera_desktop::system::WifiLinkState::Disconnected;
                status.wifi_ssid = None;
            }
            for net in &mut status.wifi_networks {
                if net.ssid == ssid {
                    net.is_saved = false;
                    net.auto_connect = false;
                    if net.is_connected {
                        net.is_connected = false;
                    }
                }
            }
        }
        SystemAction::SetWifiAutoConnect { ssid, auto_connect } => {
            network.set_auto_connect(ssid.clone(), auto_connect);
            for net in &mut status.wifi_networks {
                if net.ssid == ssid {
                    net.auto_connect = auto_connect;
                }
            }
        }
        // Publish only provider-confirmed changes via the probe revision.
        SystemAction::SetBluetooth { enabled } => bluetooth.set_enabled(enabled),
        SystemAction::ScanBluetooth => bluetooth.request_scan(),
        SystemAction::PairBluetooth { address } => bluetooth.pair(address),
        SystemAction::ConnectBluetooth { address } => bluetooth.connect(address),
        SystemAction::DisconnectBluetooth { address } => bluetooth.disconnect(address),
        SystemAction::ForgetBluetooth { address } => bluetooth.forget(address),
        SystemAction::ScanCast => {
            if !casting.is_enabled() {
                return Err(MIRACAST_DISABLED_ERROR.to_owned());
            }
            // The service owns discovery; chrome renders the snapshot it pushes
            // (merged in `iteration.rs`). No D-Bus read and no state mutation here.
            casting.start_discovery();
        }
        SystemAction::StopCastDiscovery => {
            if !casting.is_enabled() {
                return Err(MIRACAST_DISABLED_ERROR.to_owned());
            }
            casting.stop_discovery();
        }
        SystemAction::ConnectCast { sink } => {
            if !casting.is_enabled() {
                return Err(MIRACAST_DISABLED_ERROR.to_owned());
            }
            let policy = cast_video.map(|v| v.policy(&sink)).unwrap_or_default();
            casting.connect(sink, policy);
        }
        SystemAction::DisconnectCast { session } => {
            if !casting.is_enabled() {
                return Err(MIRACAST_DISABLED_ERROR.to_owned());
            }
            casting.disconnect(session);
        }
        SystemAction::SetDoNotDisturb { enabled } => {
            notifications
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_do_not_disturb(enabled);
            status.do_not_disturb = enabled;
        }
        SystemAction::SetOutputPower { powered } => {
            host.set_outputs_powered(powered)?;
        }
        SystemAction::SetPowerProfile { name } => {
            idle_process.select(&name)?;
            status.power_profile = idle_process.status();
        }
        _ => return Err("host service action requires the worker".into()),
    }
    Ok(())
}

fn validate_session_boundary(
    lock_confirmed: bool,
    action: &tessera_desktop::system::SystemAction,
) -> Result<(), String> {
    if matches!(
        action,
        tessera_desktop::system::SystemAction::SetOutputPower { powered: false }
    ) && !lock_confirmed
    {
        Err("output power-off requires a confirmed session lock".into())
    } else {
        Ok(())
    }
}

/// The reading an applied action is worth, if any.
///
/// Returns `None` for actions whose effect the user already sees (a window
/// command, a session action) and for actions that report their own outcome
/// (a refused request). Level changes and link changes have no other surface, so
/// they report here.
///
/// The current level is read from `status` *after* the action applied, so the
/// reading states the value the machine reached rather than the one it was asked
/// for.
pub(super) fn osd_for_action(
    action: &tessera_protocol::SystemAction,
    status: &tessera_desktop::system::SystemStatus,
    localizer: tessera_shell::Localizer,
) -> Option<tessera_wayland::ShellOsd> {
    use tessera_protocol::SystemAction;
    use tessera_wayland::{ShellOsd as OsdParams, ShellOsdKind as OsdKind};

    // A mute is a change the user cannot see, so it reports too — as a zero
    // level rather than a separate kind.
    let volume_reading = |status: &tessera_desktop::system::SystemStatus| OsdParams {
        kind: OsdKind::Volume,
        title: if status.muted {
            localizer.muted_volume(status.volume.unwrap_or(0))
        } else {
            localizer.volume_level(status.volume.unwrap_or(0))
        },
        detail: None,
        level: Some(if status.muted {
            0
        } else {
            status.volume.unwrap_or(0)
        }),
        critical: false,
    };

    match action {
        SystemAction::SetVolume { .. }
        | SystemAction::StepVolume { .. }
        | SystemAction::ToggleMute => Some(volume_reading(status)),
        SystemAction::SetBrightness { .. } => status.brightness.map(|level| OsdParams {
            kind: OsdKind::Brightness,
            title: localizer.brightness_level(level),
            detail: None,
            level: Some(level),
            critical: false,
        }),
        SystemAction::SetWifi { enabled } => Some(OsdParams {
            kind: OsdKind::Wireless,
            title: if *enabled {
                localizer.wireless_enabled()
            } else {
                localizer.wireless_disabled()
            },
            detail: None,
            level: None,
            critical: false,
        }),
        SystemAction::SetBluetooth { .. } => None,
        // The output picker sits inside the panel, and the panel's own marker is
        // the acknowledgement: it moves only when the sound server reports the
        // new default. A reading raised here would fire *before* that — the
        // write is a spawn the compositor does not wait on, and the server may
        // still refuse to move (a pinned stream, a device that left range). The
        // reading is raised by the probe-driven transition instead
        // (`CompositorRuntime::apply_detected_status`), which speaks only after
        // observing the machine (ADR-0215).
        SystemAction::SetAudioOutput { .. }
        | SystemAction::SetAudioProfile { .. }
        | SystemAction::SetAudioInput { .. } => None,
        // The microphone fader and its mute sit inside the panel too, and their
        // acknowledgement is the fader itself: the level the user dragged, and
        // the glyph they pressed. A transient corner reading for a control still
        // under the pointer would be noise, and it would also announce a mute
        // the server had not applied yet (ADR-0216).
        SystemAction::SetMicrophoneVolume { .. } | SystemAction::ToggleMicrophoneMute => None,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::system::SystemAction;

    #[test]
    fn explicit_level_writes_clear_mute_even_at_the_same_level() {
        let host = crate::host_system::MockHostSystem::new();
        let mut status = SystemStatus {
            volume: Some(40),
            muted: true,
            microphone_volume: Some(40),
            microphone_muted: true,
            ..Default::default()
        };
        for (action, audible) in [
            (SystemAction::SetMicrophoneVolume { level: 40 }, false),
            (SystemAction::SetVolume { level: 40 }, true),
        ] {
            let update = perform_host_action(&host, &status, action.clone()).unwrap();
            assert_eq!(
                update.volume_feedback(&status, Some(&Origin::Chrome)),
                audible
            );
            update.publish(&mut status);
            assert!(matches!(
                perform_host_action(&host, &status, action),
                Ok(HostUpdate::None)
            ));
        }
        assert!(!status.muted && !status.microphone_muted);
    }

    #[test]
    fn only_interactive_volume_changes_request_feedback() {
        let status = SystemStatus {
            volume: Some(40),
            ..Default::default()
        };
        let shell = Origin::Ipc { conn_id: 1 };
        let actor = Origin::Actor {
            conn_id: 2,
            principal: "test".into(),
        };
        let update = HostUpdate::Volume {
            level: 42,
            unmute: true,
        };
        assert!(update.volume_feedback(&status, Some(&shell)));
        assert!(!update.volume_feedback(&status, Some(&actor)));
        assert!(!HostUpdate::MicrophoneVolume(50).volume_feedback(&status, Some(&shell)));
        assert!(
            !HostUpdate::Volume {
                level: 40,
                unmute: false
            }
            .volume_feedback(&status, Some(&shell))
        );
    }

    #[test]
    fn host_worker_wakes_with_an_update_without_overwriting_other_observations() {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::time::Duration;

        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        assert!(fd >= 0);
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let host = Arc::new(crate::host_system::MockHostSystem::new());
        let host_state = host.state();
        let held = host_state.lock().unwrap();
        let worker = HostActions::spawn(host, Arc::clone(&wake)).unwrap();
        let mut status = SystemStatus::default();
        worker
            .jobs
            .try_send((SystemAction::SetBrightness { level: 55 }, status.clone()))
            .unwrap();

        let mut events = libc::pollfd {
            fd: wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut events, 1, 0) }, 0);
        assert!(matches!(
            worker.results.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(held);
        assert_eq!(unsafe { libc::poll(&mut events, 1, 2_000) }, 1);
        let (update, _) = worker
            .results
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        assert_ne!(status.brightness, Some(55));
        status.volume = Some(27);
        update.publish(&mut status);
        assert_eq!(status.brightness, Some(55));
        assert_eq!(status.volume, Some(27));
    }

    #[test]
    fn output_power_requires_confirmed_secure_presentation() {
        let action = SystemAction::SetOutputPower { powered: false };
        assert!(validate_session_boundary(false, &action).is_err());
        assert!(validate_session_boundary(true, &action).is_ok());
        assert!(
            validate_session_boundary(false, &SystemAction::SetOutputPower { powered: true })
                .is_ok()
        );
        assert!(validate_session_boundary(false, &SystemAction::ToggleMute).is_ok());
    }

    #[test]
    fn an_output_name_the_last_probe_did_not_see_is_refused() {
        // The sound server does not reject an unresolvable name: `pw-metadata`
        // exits 0 and WirePlumber persists it as the stored default, evicting
        // the user's real preference. The write cannot be validated afterwards,
        // so it is validated before the spawn.
        let outputs = vec![tessera_desktop::system::AudioOutput {
            name: "alsa_output.pci-speaker".into(),
            description: "Built-in Speaker".into(),
            kind: tessera_desktop::system::AudioOutputKind::Speaker,
            is_default: true,
        }];
        assert!(audio_node_observed(&outputs, "alsa_output.pci-speaker"));
        assert!(
            !audio_node_observed(&outputs, "bogus_node_xyz"),
            "an unlisted name would overwrite the persisted default with garbage"
        );
        // No inventory means no sound server answered, so no name can resolve.
        assert!(
            !audio_node_observed::<tessera_desktop::system::AudioOutput>(
                &[],
                "alsa_output.pci-speaker"
            )
        );
        // A node name is matched exactly: a prefix or a case variant is a
        // different node, and a near-miss is how a silent wrong-device switch
        // would happen.
        assert!(!audio_node_observed(&outputs, "alsa_output.pci-speake"));
        assert!(!audio_node_observed(&outputs, "ALSA_OUTPUT.PCI-SPEAKER"));
    }

    #[test]
    fn an_input_name_the_last_probe_did_not_see_is_refused() {
        // The input half of the same defense (ADR-0216). The sound server
        // accepts an unresolvable capture default just as it accepts an
        // unresolvable playback one, and WirePlumber persists it, so the name is
        // validated against the last observation before the write.
        let inputs = vec![tessera_desktop::system::AudioInput {
            name: "alsa_input.pci-builtin".into(),
            description: "Built-in Microphone".into(),
            kind: tessera_desktop::system::AudioInputKind::BuiltIn,
            is_default: true,
        }];
        assert!(audio_node_observed(&inputs, "alsa_input.pci-builtin"));
        assert!(!audio_node_observed(&inputs, "alsa_input.pci-other"));
        assert!(!audio_node_observed::<tessera_desktop::system::AudioInput>(
            &[],
            "alsa_input.pci-builtin"
        ));
    }

    #[test]
    fn bluetooth_power_dispatch_waits_for_provider_confirmation() {
        for enabled in [true, false] {
            let action = SystemAction::SetBluetooth { enabled };
            assert!(!action_uses_host_service(&action));
            assert!(osd_for_action(&action, &Default::default(), Default::default()).is_none());
        }
    }

    #[test]
    fn dispatching_a_microphone_change_reports_nothing() {
        // The fader and its glyph are the acknowledgement, and both are still
        // under the pointer; a corner reading would be noise and would announce
        // a state the server had not applied yet (ADR-0216).
        let status = tessera_desktop::system::SystemStatus {
            microphone_volume: Some(60),
            ..tessera_desktop::system::SystemStatus::default()
        };
        for action in [
            SystemAction::ToggleMicrophoneMute,
            SystemAction::SetMicrophoneVolume { level: 30 },
            SystemAction::SetAudioInput {
                name: "alsa_input.pci-builtin".into(),
            },
        ] {
            assert!(
                osd_for_action(&action, &status, tessera_shell::Localizer::default()).is_none(),
                "{action:?} must not raise a reading"
            );
        }
    }

    #[test]
    fn a_network_snapshot_merges_only_what_its_backend_owns() {
        use tessera_desktop::system::{NetworkState, SystemStatus, WifiLinkState};
        use tessera_network::{BackendKind, NetworkSnapshot};

        let mut status = SystemStatus {
            network: NetworkState::Wired,
            network_interface: "enp3s0".into(),
            ..SystemStatus::default()
        };
        // NetworkManager owns the primary link: its answer replaces the sysfs
        // fallback.
        let nm = NetworkSnapshot {
            available: true,
            backend: BackendKind::NetworkManager,
            network: NetworkState::Wifi,
            network_authoritative: true,
            network_interface: "wlan0".into(),
            wifi_enabled: Some(true),
            wifi_state: WifiLinkState::Connected,
            wifi_ssid: Some("Home-WiFi-5G".into()),
            ..NetworkSnapshot::default()
        };
        apply_network_snapshot(&mut status, &nm);
        assert_eq!(status.network, NetworkState::Wifi);
        assert_eq!(status.network_interface, "wlan0");
        assert_eq!(status.wifi_ssid.as_deref(), Some("Home-WiFi-5G"));

        // kestrel owns only the station role: its Wi-Fi fields apply, but the
        // wired primary link remains the sysfs probe's answer.
        let mut status = SystemStatus {
            network: NetworkState::Wired,
            network_interface: "enp3s0".into(),
            ..SystemStatus::default()
        };
        let kestrel = NetworkSnapshot {
            available: true,
            backend: BackendKind::Kestrel,
            network: NetworkState::Offline,
            network_authoritative: false,
            network_interface: "wlan0".into(),
            wifi_enabled: Some(true),
            wifi_state: WifiLinkState::Disconnected,
            ..NetworkSnapshot::default()
        };
        apply_network_snapshot(&mut status, &kestrel);
        assert_eq!(status.network, NetworkState::Wired);
        assert_eq!(status.network_interface, "enp3s0");
        assert_eq!(status.wifi_enabled, Some(true));

        // No service: Wi-Fi is unavailable, but the coarse wired link stays.
        let unavailable = NetworkSnapshot::unavailable(BackendKind::Unavailable, "not reachable");
        apply_network_snapshot(&mut status, &unavailable);
        assert_eq!(status.wifi_enabled, None);
        assert_eq!(status.wifi_ssid, None);
        assert_eq!(status.network, NetworkState::Wired);
        assert_eq!(status.network_interface, "enp3s0");
    }

    #[test]
    fn dispatching_an_output_switch_reports_nothing() {
        // The write is a spawn the compositor does not wait on, and the sound
        // server refuses some moves outright. A reading raised at dispatch would
        // therefore announce a move that may not happen (ADR-0215).
        let status = tessera_desktop::system::SystemStatus {
            audio_outputs: vec![tessera_desktop::system::AudioOutput {
                name: "alsa_output.pci-hdmi2".into(),
                description: "Living Room TV".into(),
                kind: tessera_desktop::system::AudioOutputKind::Hdmi,
                is_default: false,
            }],
            ..tessera_desktop::system::SystemStatus::default()
        };
        assert!(
            osd_for_action(
                &SystemAction::SetAudioOutput {
                    name: "alsa_output.pci-hdmi2".into(),
                },
                &status,
                tessera_shell::Localizer::default(),
            )
            .is_none()
        );
    }

    #[test]
    fn a_switch_is_reported_only_once_the_marker_has_moved() {
        // The reading is computed from two observations, so it speaks only after
        // the machine has answered. It names the output in the server's own
        // words: a node name such as `alsa_output.pci-…HiFi__HDMI2__sink` is an
        // implementation identity, not something to show a person.
        let speaker = |is_default| tessera_desktop::system::AudioOutput {
            name: "alsa_output.pci-speaker".into(),
            description: "Built-in Speaker".into(),
            kind: tessera_desktop::system::AudioOutputKind::Speaker,
            is_default,
        };
        let tv = |is_default| tessera_desktop::system::AudioOutput {
            name: "alsa_output.pci-hdmi2".into(),
            description: "Living Room TV".into(),
            kind: tessera_desktop::system::AudioOutputKind::Hdmi,
            is_default,
        };
        let snapshot = |outputs: Vec<tessera_desktop::system::AudioOutput>| {
            tessera_desktop::system::SystemStatus {
                audio_outputs: outputs,
                ..tessera_desktop::system::SystemStatus::default()
            }
        };

        let before = snapshot(vec![speaker(true), tv(false)]);
        assert_eq!(
            audio_output_default_change(&before, &snapshot(vec![speaker(false), tv(true)])),
            Some("Living Room TV".into())
        );
        // Re-listing the same default is not a switch.
        assert_eq!(
            audio_output_default_change(&before, &snapshot(vec![speaker(true), tv(false)])),
            None
        );
        // The first observation of a list is not a switch either: nothing moved,
        // the list simply arrived.
        let empty = snapshot(Vec::new());
        assert_eq!(
            audio_output_default_change(&empty, &snapshot(vec![speaker(false), tv(true)])),
            None
        );
        // And a list with no default marker at all reports nothing.
        assert_eq!(
            audio_output_default_change(&before, &snapshot(vec![speaker(false), tv(false)])),
            None
        );
    }

    #[test]
    fn set_audio_profile_validates_observed_device_and_profile() {
        let host = crate::host_system::MockHostSystem::new();
        let empty = tessera_desktop::system::SystemStatus::default();
        assert!(
            perform_host_action(
                &host,
                &empty,
                SystemAction::SetAudioProfile {
                    device: "bluez_card.mock".into(),
                    profile: "a2dp-sink".into(),
                },
            )
            .is_err()
        );

        let device = tessera_desktop::system::AudioDevice {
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
        };
        host.audio()
            .state()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .push(device.clone());
        let status = tessera_desktop::system::SystemStatus {
            audio_devices: vec![device],
            ..tessera_desktop::system::SystemStatus::default()
        };

        assert!(
            perform_host_action(
                &host,
                &status,
                SystemAction::SetAudioProfile {
                    device: "bluez_card.other".into(),
                    profile: "a2dp-sink".into(),
                },
            )
            .is_err()
        );
        assert!(
            perform_host_action(
                &host,
                &status,
                SystemAction::SetAudioProfile {
                    device: "bluez_card.mock".into(),
                    profile: "bogus".into(),
                },
            )
            .is_err()
        );
        let action = SystemAction::SetAudioProfile {
            device: "bluez_card.mock".into(),
            profile: "headset-head-unit".into(),
        };
        assert!(osd_for_action(&action, &status, tessera_shell::Localizer::default()).is_none());
        assert!(matches!(
            perform_host_action(&host, &status, action),
            Ok(HostUpdate::None)
        ));
        let updated = host.detect_status().audio_devices;
        assert!(updated[0].profiles[1].is_active);
    }
}
