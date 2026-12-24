use super::*;

impl CompositorRuntime<'_> {
    pub(super) fn reconcile_probes_and_icons(&mut self) {
        let pending_status = self
            .probes
            .pending_status
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(mut detected) = pending_status {
            detected.do_not_disturb = self.probes.system_status.do_not_disturb;
            self.idle_process.power_source(detected.power.on_battery);
            detected.power_profile = self.idle_process.status();
            detected.idle_inhibited = self.server.idle_inhibited();
            // Compositor-owned like `idle_inhibited`: the live capture stream
            // count and the cast/virtual-display counts (ADR-0128, ADR-0188)
            // must survive a host status sample.
            detected.capture_streams = self.probes.system_status.capture_streams;
            detected.virtual_displays = self.probes.system_status.virtual_displays;
            detected.cast_streams = self.probes.system_status.cast_streams;
            detected.cast = self
                .probes
                .casting
                .try_snapshot()
                .unwrap_or_else(|| self.probes.system_status.cast.clone());
            let mut input_status = self.host.input_status();
            // The backend has no keyboard device model; the runtime owns the
            // persisted repeat profile.
            input_status.keyboard = self.probes.system_status.input.keyboard;
            detected.input = input_status;
            detected.display = self.probes.system_status.display.clone();
            if let Some(network) = self.probes.network.try_snapshot() {
                apply_network_snapshot(&mut detected, &network);
            } else {
                detected.wifi_enabled = self.probes.system_status.wifi_enabled;
                detected.wifi_state = self.probes.system_status.wifi_state;
                detected
                    .wifi_ssid
                    .clone_from(&self.probes.system_status.wifi_ssid);
                detected
                    .wifi_networks
                    .clone_from(&self.probes.system_status.wifi_networks);
                detected.network = self.probes.system_status.network;
                detected
                    .network_interface
                    .clone_from(&self.probes.system_status.network_interface);
            }
            // Only a usable provider can report a controllable adapter.
            if let Some(bluetooth) = self.probes.bluetooth.try_snapshot() {
                detected.bluetooth_enabled = bluetooth.enabled;
                detected.bluetooth_state = bluetooth.state;
                detected.bluetooth_devices = bluetooth.devices;
            } else {
                detected.bluetooth_enabled = self.probes.system_status.bluetooth_enabled;
                detected.bluetooth_state = self.probes.system_status.bluetooth_state;
                detected
                    .bluetooth_devices
                    .clone_from(&self.probes.system_status.bluetooth_devices);
            }
            if detected != self.probes.system_status {
                // An output switch is acknowledged only here, where the server's
                // own default marker has actually moved. The write that asked
                // for it returned without waiting (and `pw-metadata` reports
                // success even when it cannot resolve the name), so a reading
                // raised at dispatch would announce a move that may never have
                // happened (ADR-0215).
                let moved_to = audio_output_default_change(&self.probes.system_status, &detected);
                // The material ceilings read the level and the source, never
                // the time estimate, so a moving estimate is not a power move.
                let level = |status: &tessera_desktop::system::SystemStatus| {
                    status.battery.map(|b| (b.percent, b.charging))
                };
                let power_moved = self.probes.system_status.power != detected.power
                    || level(&self.probes.system_status) != level(&detected);
                let receivers_changed =
                    self.probes.system_status.cast.receivers != detected.cast.receivers;
                self.probes.system_status = detected;
                if receivers_changed {
                    self.publish_settings();
                }
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
                // Status widgets live in the shell panel and commit their own damage.
                // Aperture's output list is preserved by this probe.
                // The material's power rules (ADR-0252): a plug, a drain past
                // the low line or a profile change can move what is drawn.
                // Settings shows the outcome, so a change republishes it; the
                // revision stays, since no setting changed.
                if power_moved
                    && apply_appearance(
                        &mut self.shell,
                        &effective_desktop_preferences(self.config.as_ref()),
                        self.config.as_ref(),
                    )
                {
                    self.mark_compositor_chrome_dirty();
                    self.publish_settings();
                }
                if let Some(description) = moved_to {
                    self.server
                        .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(
                            tessera_wayland::ShellOsd {
                                kind: tessera_wayland::ShellOsdKind::Output,
                                title: self.shell.localizer().audio_output(&description),
                                detail: None,
                                level: None,
                                critical: false,
                            },
                        ));
                }
                self.poll_power_source_change();
            }
            // Evaluate unchanged samples too: a warning
            // skipped behind a lock or another modal retries on the next tick.
            self.poll_battery_warning();
        }

        // Reconcile real-time asynchronous network state changes (ADR-0242).
        // Gate on the lock-free atomic revision and use `try_snapshot()` so the
        // frame thread never blocks on the `nice +10` background worker
        // (no priority inversion) and performs zero allocations when unchanged.
        let net_rev = self.probes.network.revision();
        if net_rev != self.probes.last_network_revision
            && let Some(network_snapshot) = self.probes.network.try_snapshot()
        {
            self.probes.last_network_revision = net_rev;
            if let Some(event) = self.feedback.observe_wifi(&network_snapshot) {
                self.feedback_event(event, std::time::Instant::now());
            }
            let mut network_changed = false;
            if network_snapshot.available {
                if self.probes.system_status.wifi_enabled != network_snapshot.wifi_enabled {
                    self.probes.system_status.wifi_enabled = network_snapshot.wifi_enabled;
                    network_changed = true;
                }
                if self.probes.system_status.wifi_state != network_snapshot.wifi_state {
                    self.probes.system_status.wifi_state = network_snapshot.wifi_state;
                    network_changed = true;
                }
                if self.probes.system_status.wifi_ssid != network_snapshot.wifi_ssid {
                    self.probes.system_status.wifi_ssid = network_snapshot.wifi_ssid.clone();
                    network_changed = true;
                }
                if self.probes.system_status.wifi_networks != network_snapshot.wifi_networks {
                    self.probes.system_status.wifi_networks =
                        network_snapshot.wifi_networks.clone();
                    network_changed = true;
                }
                if network_snapshot.network_authoritative {
                    if self.probes.system_status.network != network_snapshot.network {
                        self.probes.system_status.network = network_snapshot.network;
                        network_changed = true;
                    }
                    if self.probes.system_status.network_interface
                        != network_snapshot.network_interface
                    {
                        self.probes.system_status.network_interface =
                            network_snapshot.network_interface;
                        network_changed = true;
                    }
                }
            } else if self.probes.system_status.wifi_enabled.is_some()
                || self.probes.system_status.wifi_ssid.is_some()
                || !self.probes.system_status.wifi_networks.is_empty()
            {
                self.probes.system_status.wifi_enabled = None;
                self.probes.system_status.wifi_ssid = None;
                self.probes.system_status.wifi_state =
                    tessera_desktop::system::WifiLinkState::Disconnected;
                self.probes.system_status.wifi_networks.clear();
                network_changed = true;
            }
            if network_changed {
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
            }
        }

        // Reconcile real-time asynchronous Bluetooth state changes (ADR-0175)
        // using the same lock-free revision gate + non-blocking `try_snapshot()`.
        let bt_rev = self.probes.bluetooth.revision();
        if bt_rev != self.probes.last_bluetooth_revision
            && let Some((bluetooth_snap, notice)) = self.probes.bluetooth.try_update()
        {
            self.probes.last_bluetooth_revision = bt_rev;
            if let Some(event) = self.feedback.observe_bluetooth(&bluetooth_snap) {
                self.feedback_event(event, std::time::Instant::now());
            }
            if let Some(notice) = notice {
                use crate::bluetooth::BluetoothNotice;
                let localizer = self.shell.localizer();
                let title = match notice {
                    BluetoothNotice::Power { enabled: true } => localizer.bluetooth_enabled(),
                    BluetoothNotice::Power { enabled: false } => localizer.bluetooth_disabled(),
                    BluetoothNotice::Failed => localizer.bluetooth_failed(),
                };
                self.server
                    .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(
                        tessera_wayland::ShellOsd {
                            kind: tessera_wayland::ShellOsdKind::Bluetooth,
                            title,
                            detail: None,
                            level: None,
                            critical: false,
                        },
                    ));
            }
            let mut bluetooth_changed =
                self.probes.system_status.bluetooth_enabled != bluetooth_snap.enabled;
            self.probes.system_status.bluetooth_enabled = bluetooth_snap.enabled;
            if self.probes.system_status.bluetooth_state != bluetooth_snap.state {
                self.probes.system_status.bluetooth_state = bluetooth_snap.state;
                bluetooth_changed = true;
            }
            if self.probes.system_status.bluetooth_devices != bluetooth_snap.devices {
                self.probes.system_status.bluetooth_devices = bluetooth_snap.devices;
                bluetooth_changed = true;
            }
            if bluetooth_changed {
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
            }
        }
        // Input device presence/config only moves on hotplug or a settings
        // write, and the probe interrogates libinput per device — throttle
        // it instead of running it on every frame-loop wakeup. A device
        // hotplug re-probes within the interval because the probe is due
        // whenever the last one is older than the interval; the settings
        // path below also refreshes immediately after applying a config.
        if self.probes.input_status_last_probe.elapsed() >= INPUT_STATUS_PROBE_INTERVAL {
            self.probes.input_status_last_probe = std::time::Instant::now();
            let mut input_status = self.host.input_status();
            // The backend has no keyboard device model; the runtime owns the
            // persisted repeat profile.
            input_status.keyboard = self.probes.system_status.input.keyboard;
            if input_status != self.probes.system_status.input {
                self.probes.system_status.input = input_status;
                self.publish_settings();
            }
        }
        self.poll_configuration();

        if app_scan_due(
            std::time::Instant::now(),
            self.catalog.next_app_scan,
            self.server.session_locked(),
        ) {
            self.queue_app_scan();
        }
        // A catalog rescan delivers its icons as decoded bitmaps on a worker
        // thread; the GPU upload for all of them is spread across frames here
        // rather than landing on one. Always publish and invalidate retained
        // textures. Only a visible catalog consumer needs an output repaint.
        if self.advance_icon_upload() && self.shell.compositor_catalog_visible() {
            self.damage.mark_chrome_dirty();
        }
        while let Some(tessera_shell::catalog::ScanResult {
            icon_theme: refreshed_theme,
            scale: refreshed_scale,
            apps: refreshed,
            snapshot: refreshed_snapshot,
            decoded: refreshed_decoded,
        }) = self.catalog.app_scanner.try_result()
        {
            let catalog_changed = refreshed != self.catalog.launcher_apps;
            let icons_changed = refreshed_snapshot != self.catalog.icon_snapshot;
            let theme_changed = refreshed_theme != self.catalog.icon_theme;
            let scale_changed = refreshed_scale != self.catalog.icon_scale;
            // The catalog is published with its textures, never before them:
            // chrome draws from the most recently pushed `AppCatalog`, so
            // pushing one naming a cache that is still uploading would leave
            // components pointing at a cache the next publish frees.
            self.catalog.pending_catalog = None;
            if catalog_changed || icons_changed || theme_changed || scale_changed {
                log::info!(
                    "launcher: application catalog/icons changed ({} -> {}, theme {} -> {})",
                    self.catalog.launcher_apps.len(),
                    refreshed.len(),
                    self.catalog.icon_theme,
                    refreshed_theme
                );
                // The worker already decoded every icon off the frame loop;
                // only the GPU texture upload happens here, and it is spread
                // across frames by `advance_icon_upload`.
                self.catalog.icon_upload = Some(IconUpload::new(refreshed_decoded));
                self.catalog.pending_catalog = Some(PendingCatalog {
                    apps: refreshed.clone(),
                    snapshot: refreshed_snapshot.clone(),
                    theme: refreshed_theme.clone(),
                    scale: refreshed_scale,
                });
            } else {
                // Nothing changed: a rescan that resolved identical icons must
                // not rebuild every texture. The decoded set is dropped here.
                log::trace!("launcher: application scan found no change");
                self.catalog.launcher_apps = refreshed;
                self.catalog.icon_snapshot = refreshed_snapshot;
                self.catalog.icon_theme = refreshed_theme;
                self.catalog.icon_scale = refreshed_scale;
            }
        }
    }
}
