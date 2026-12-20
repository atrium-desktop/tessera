use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ConfigReloadImpact {
    pub(super) display_changed: bool,
    pub(super) input_changed: bool,
    /// Changes that affect compositor-drawn window frames/shadows/layout even
    /// when compositor-owned chrome is idle.
    pub(super) compositor_scene_changed: bool,
    /// Changes that affect compositor-owned chrome (`self.shell`) only while it
    /// is actively composing pixels.
    pub(super) compositor_chrome_changed: bool,
}

pub(super) fn classify_config_reload(
    before: Option<&tessera_config::Config>,
    after: Option<&tessera_config::Config>,
) -> ConfigReloadImpact {
    let display_changed = before.map(|config| (&config.display, &config.outputs))
        != after.map(|config| (&config.display, &config.outputs));
    let input_changed = before.map(|config| &config.input) != after.map(|config| &config.input);
    let compositor_scene_changed = before.map(|config| {
        (
            config.ui.window_decorations,
            config.ui.window_shadow,
            &config.layout,
        )
    }) != after.map(|config| {
        (
            config.ui.window_decorations,
            config.ui.window_shadow,
            &config.layout,
        )
    });
    let compositor_chrome_changed = before.and_then(|c| c.appearance.resolved_theme)
        != after.and_then(|c| c.appearance.resolved_theme)
        || effective_desktop_preferences(before) != effective_desktop_preferences(after)
        || before.map(|config| (&config.ui, &config.hot_zones, &config.accessibility))
            != after.map(|config| (&config.ui, &config.hot_zones, &config.accessibility));
    ConfigReloadImpact {
        display_changed,
        input_changed,
        compositor_scene_changed,
        compositor_chrome_changed,
    }
}

impl CompositorRuntime<'_> {
    /// Flag compositor-owned chrome damage only when compositor chrome
    /// currently contributes pixels. Out-of-process `tessera-shell` panels
    /// (Dock, OSD, Skylight HUD, Control Center, Toast, BatteryAlert, Pivot)
    /// carry their own Wayland surface damage (ADR-0297).
    pub(super) fn mark_compositor_chrome_dirty(&mut self) {
        if self.shell.requires_composition() {
            self.damage.mark_chrome_dirty();
        }
    }

    pub(super) fn publish_settings(&mut self) {
        publish_settings_parts(
            self.settings_revision,
            &self.probes.system_status,
            self.config.as_ref(),
            &mut self.shell,
            &self.live,
            &self.ipc,
        );
    }

    /// Apply a worker-owned configuration snapshot on the compositor.
    fn install_configuration(&mut self, mut snapshot: Option<tessera_config::Config>) {
        if let Some(next) = snapshot.as_mut()
            && let Some(error) = &next.appearance.theme_error
        {
            log::warn!("theme: {error}; retaining previous colors");
            next.retain_theme_on_error(self.config.as_ref());
        }
        let icon_theme = effective_desktop_preferences(self.config.as_ref()).icon_theme;
        let wallpaper_before_reload = self
            .config
            .as_ref()
            .map(|config| config.wallpaper.clone())
            .unwrap_or_default();
        let previous = std::mem::replace(&mut self.config, snapshot);
        let impact = classify_config_reload(previous.as_ref(), self.config.as_ref());
        apply_config_snapshot(
            self.config.as_ref(),
            &mut self.keymap,
            &mut self.gesture_map,
            self.server,
            &mut self.shell,
            &mut self.cursor_cache,
        );
        if impact.display_changed {
            self.damage.mark_output_policy_dirty();
            self.damage.mark_chrome_dirty();
        } else if impact.compositor_scene_changed {
            self.damage.mark_chrome_dirty();
        } else if impact.compositor_chrome_changed {
            self.mark_compositor_chrome_dirty();
        }
        // Built-in scope executable allowlists follow the reload
        // (ADR-0128): the next connection handshake resolves against
        // the fresh table.
        self.live.set_scope_executables(
            self.config
                .as_ref()
                .map(|config| config.ipc.scope_executables.clone())
                .unwrap_or_default(),
        );
        let wallpaper_after_reload = self
            .config
            .as_ref()
            .map(|config| config.wallpaper.clone())
            .unwrap_or_default();
        if wallpaper_before_reload != wallpaper_after_reload {
            self.wallpaper_reload_pending = true;
        }
        if let Some(wallpaper) = self.wallpaper.as_mut() {
            wallpaper.set_reduced_motion(
                self.config
                    .as_ref()
                    .is_some_and(|config| config.ui.reduced_motion),
            );
        }
        self.capture.screenshot_dir = self
            .config
            .as_ref()
            .map(|c| std::path::PathBuf::from(&c.screenshot.save_dir))
            .unwrap_or_else(tessera_config::default_screenshot_dir);
        // Output follow-through: hand the backend the fresh mode
        // requests, then re-feed its current geometries so a policy
        // *removed* from the file reverts to the backend-reported value
        // instead of lingering in the live output set. Direct DRM queues
        // a live re-modeset after its in-flight page flip retires.
        if impact.input_changed {
            let mut input_status = self.host.set_input_config(
                self.config
                    .as_ref()
                    .map(|c| c.input.clone())
                    .unwrap_or_default(),
            );
            input_status.keyboard = self
                .config
                .as_ref()
                .map(|c| c.input.keyboard)
                .unwrap_or_default();
            self.server.set_keyboard_repeat(input_status.keyboard);
            self.probes.system_status.input = input_status;
        }
        if impact.display_changed {
            self.host
                .set_configured_modes(configured_output_modes(self.config.as_ref()));
            self.host.set_configured_topology(
                configured_display_topology(self.config.as_ref()),
                configured_output_policies(self.config.as_ref()),
            );
            self.host
                .set_configured_color_policies(configured_color_policies(self.config.as_ref()));
            self.host
                .set_configured_icc_profiles(configured_icc_profiles(self.config.as_ref()));
            self.server.set_color_pipeline(self.host.color_pipeline());
            self.server.set_outputs(self.host.output_infos());
            self.live.set_outputs(self.server.output_infos_owned());
            if let Some(logical) = self
                .server
                .output_infos()
                .first()
                .map(|output| output.geometry.logical_size())
            {
                self.input_acc.display_size = (logical.w.max(1) as f32, logical.h.max(1) as f32);
            }
            self.probes.system_status.display = tessera_desktop::settings::DisplayStatus {
                configurable: self.host.name() == "drm",
                topology: configured_display_topology(self.config.as_ref()),
                outputs: self.server.output_infos_owned(),
                vrr_modes: configured_vrr_modes(self.config.as_ref()),
                error: None,
                pending_revert_seconds: None,
            };
        }
        publish_system_status_parts(
            &self.probes.system_status,
            &mut self.shell,
            &self.live,
            &self.ipc,
        );
        self.idle_process.reconfigure(
            self.config
                .as_ref()
                .map(|config| config.idle)
                .unwrap_or_default(),
        );
        self.input_method_process.reconfigure(
            self.config
                .as_ref()
                .and_then(|config| config.input_method.effective_command())
                .map(<[String]>::to_vec),
            &mut *self.server,
        );
        // Theme selection follows the same live-reload contract as the
        // rest of the effective desktop-preferences snapshot.
        if icon_theme != effective_desktop_preferences(self.config.as_ref()).icon_theme {
            self.queue_app_scan();
        }
    }

    pub(super) fn poll_configuration(&mut self) {
        match self.config_worker.poll() {
            Some(ConfigCompletion::Edit(result)) => {
                if let Some(request) = self.pending_settings.take() {
                    self.complete_settings(request, result);
                } else if let Err(error) = result {
                    log::warn!("config: {error}");
                }
            }
            Some(ConfigCompletion::Reload(Ok(config))) => {
                // An explicit external edit supersedes an unconfirmed live preview.
                self.pending_display_revert = None;
                self.probes.system_status.display.pending_revert_seconds = None;
                self.install_configuration(config);
                self.settings_revision = self.settings_revision.saturating_add(1);
                self.publish_settings();
            }
            Some(ConfigCompletion::Reload(Err(error))) => log::warn!("config: {error}"),
            Some(ConfigCompletion::Unchanged) | None => {}
        }
        self.tick_display_revert();
    }

    pub(super) fn drain_settings(&mut self) {
        if self.config_worker.busy() {
            return;
        }
        for index in 0.. {
            let Some(request) = self.ingress.settings_control_rx.take(index) else {
                break;
            };
            if !request.reply.admit() {
                request.reply.send(Err("request admission expired".into()));
                continue;
            }
            let expected = request.expected_revision;
            self.submit_settings(
                expected,
                PendingSettings {
                    origin: request.origin,
                    action: request.action,
                    reply: Some(request.reply),
                },
            );
            if self.config_worker.busy() {
                break;
            }
        }
    }

    fn submit_settings(&mut self, expected: Option<u64>, request: PendingSettings) {
        let work = self.prepare_settings(expected, &request.action);
        match work.and_then(|work| self.config_worker.submit(work)) {
            Ok(()) => self.pending_settings = Some(request),
            Err(error) => self.publish_settings_result(request, self.settings_revision, Err(error)),
        }
    }

    fn prepare_settings(
        &self,
        expected: Option<u64>,
        action: &tessera_protocol::SettingsAction,
    ) -> Result<ConfigWork, String> {
        use tessera_config::ConfigEdit;
        use tessera_protocol::SettingsAction;

        if self.server.session_locked() || !self.host.is_active() {
            return Err("session is locked or inactive".into());
        }
        if let Some(expected) = expected
            && expected != self.settings_revision
        {
            return Err(format!(
                "settings revision conflict: expected {expected}, actual {}",
                self.settings_revision
            ));
        }
        action.validate().map_err(str::to_owned)?;
        if self.pending_display_revert.is_some()
            && !matches!(action, SettingsAction::ConfirmDisplay)
        {
            return Err("confirm the active display preview or let it expire".into());
        }

        let mut mode = EditMode::Persist;
        let edit = match action {
            SettingsAction::SetDisplay { settings } => {
                validate_display_settings(settings, self.server, self.host)?;
                if settings.tentative {
                    mode = EditMode::Preview;
                }
                ConfigEdit::SetOutput {
                    settings: settings.clone(),
                }
            }
            SettingsAction::ConfirmDisplay => {
                mode = EditMode::Confirm;
                let pending = self
                    .pending_display_revert
                    .as_ref()
                    .filter(|pending| std::time::Instant::now() < pending.deadline)
                    .ok_or_else(|| "no active display preview".to_owned())?;
                validate_display_settings(&pending.settings, self.server, self.host)?;
                ConfigEdit::SetOutput {
                    settings: pending.settings.clone(),
                }
            }
            SettingsAction::SetDisplayTopology { topology } => {
                if self.host.name() == "headless" {
                    return Err(
                        "display topology settings are unavailable in a headless session".into(),
                    );
                }
                if self.host.name() != "drm" {
                    return Err(
                        "the outer compositor owns display settings in a nested session".into(),
                    );
                }
                ConfigEdit::SetDisplayTopology {
                    topology: *topology,
                }
            }
            SettingsAction::SetInput { config } => ConfigEdit::SetInput {
                touchpad: config.touchpad,
                mouse: config.mouse,
                keyboard: config.keyboard,
                mappings: config.mappings.clone(),
            },
            SettingsAction::SetDesktopPreferences { preferences } => {
                ConfigEdit::SetDesktopPreferences {
                    preferences: preferences_for_persistence(
                        self.config.as_ref(),
                        preferences.clone(),
                        &PreferenceOverrides::from_env(),
                    ),
                }
            }
            SettingsAction::SetSounds { settings } => ConfigEdit::SetSounds {
                settings: *settings,
            },
            SettingsAction::SetCastVideo { preferences } => ConfigEdit::SetCastVideo {
                preferences: preferences.clone(),
            },
            SettingsAction::SetIdle { settings } => ConfigEdit::SetIdle {
                settings: *settings,
            },
            SettingsAction::SetHotZones { bindings } => ConfigEdit::SetHotZones {
                bindings: bindings.clone(),
            },
            SettingsAction::SetDock { settings } => ConfigEdit::SetDockMinimizeAnimation {
                style: settings.minimize_animation,
            },
            SettingsAction::SetWallpaper { settings } => {
                use tessera_config::WallpaperMode;
                let mode = match settings.mode.as_str() {
                    "video" => WallpaperMode::Video,
                    "3d" => WallpaperMode::ThreeD,
                    "parallax" => WallpaperMode::Parallax,
                    _ => WallpaperMode::Image,
                };
                let source = settings
                    .source
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                if matches!(mode, WallpaperMode::Video | WallpaperMode::ThreeD) && source.is_none()
                {
                    return Err(format!(
                        "wallpaper mode '{}' requires a source path",
                        settings.mode
                    ));
                }
                ConfigEdit::SetWallpaper { mode, source }
            }
        };
        Ok(ConfigWork::Edit { edit, mode })
    }

    fn complete_settings(
        &mut self,
        request: PendingSettings,
        result: Result<PreparedSettings, String>,
    ) {
        use tessera_protocol::SettingsAction;
        let before = self.settings_revision;
        let result = result.and_then(|prepared| {
            let mut snapshot = prepared.config;
            match &request.action {
                SettingsAction::SetDisplay { settings } if settings.tentative => {
                    if self.server.session_locked() || !self.host.is_active() {
                        return Err("session is locked or inactive".into());
                    }
                    validate_display_settings(settings, self.server, self.host)?;
                    if let Some(current) = self.config.as_ref() {
                        let mut candidate = current.clone();
                        candidate.outputs = snapshot.outputs;
                        candidate.display = snapshot.display;
                        snapshot = candidate;
                    }
                    self.pending_display_revert = Some(PendingDisplayRevert {
                        settings: settings.clone(),
                        previous: self.config.clone(),
                        deadline: std::time::Instant::now() + DISPLAY_REVERT_DURATION,
                    });
                }
                SettingsAction::ConfirmDisplay => {
                    self.pending_display_revert = None;
                }
                _ => {}
            }
            let preview = matches!(request.action, SettingsAction::SetSounds { .. })
                && matches!(
                    request.origin,
                    tessera_protocol::Origin::Ipc { .. } | tessera_protocol::Origin::Chrome
                )
                && {
                    let old = self.config.as_ref().map(|c| c.sounds).unwrap_or_default();
                    old.theme != snapshot.sounds.theme || old.volume != snapshot.sounds.volume
                };
            self.install_configuration(Some(snapshot));
            self.probes.system_status.display.pending_revert_seconds = self
                .pending_display_revert
                .as_ref()
                .map(|_| DISPLAY_REVERT_DURATION.as_secs() as u32);
            self.settings_revision = self.settings_revision.saturating_add(1);
            if let Some(warning) = prepared.durability_warning {
                return Err(warning);
            }
            if preview {
                self.feedback_event(
                    super::feedback::Event::SoundPreview,
                    std::time::Instant::now(),
                );
            }
            Ok(tessera_protocol::SettingsReceipt {
                revision: self.settings_revision,
            })
        });
        if matches!(request.action, SettingsAction::ConfirmDisplay)
            && result.is_err()
            && self.settings_revision == before
        {
            self.revert_display_preview();
        }
        self.publish_settings_result(request, before, result);
    }

    fn publish_settings_result(
        &mut self,
        request: PendingSettings,
        before_revision: u64,
        result: Result<tessera_protocol::SettingsReceipt, String>,
    ) {
        use tessera_protocol::{Effect, JournalMutation, SettingsAction};
        if matches!(
            &request.action,
            SettingsAction::SetDisplay { .. }
                | SettingsAction::SetDisplayTopology { .. }
                | SettingsAction::ConfirmDisplay
        ) {
            self.probes.system_status.display.error = result.as_ref().err().cloned();
        }
        self.publish_settings();
        let effect = match &result {
            Err(reason) if self.settings_revision == before_revision => Effect::Refused {
                reason: reason.clone(),
            },
            _ => Effect::Applied,
        };
        journal_mutation_effect_and_broadcast(
            &self.journal,
            &self.ipc,
            self.start.elapsed().as_millis() as u64,
            request.origin,
            JournalMutation::Settings {
                action: request.action,
                before_revision,
                after_revision: self.settings_revision,
            },
            effect,
        );
        if let Some(reply) = request.reply {
            reply.send(result);
        }
    }

    pub(super) fn display_preview_deadline(&self) -> Option<std::time::Instant> {
        if self.pending_settings.as_ref().is_some_and(|request| {
            matches!(
                request.action,
                tessera_protocol::SettingsAction::ConfirmDisplay
            )
        }) {
            return None;
        }
        self.pending_display_revert
            .as_ref()
            .map(|preview| preview.deadline)
    }

    fn tick_display_revert(&mut self) {
        let Some(preview) = self.pending_display_revert.as_ref() else {
            return;
        };
        let Some(deadline) = self.display_preview_deadline() else {
            return;
        };
        let now = std::time::Instant::now();
        if now >= deadline
            || self.server.session_locked()
            || !self
                .server
                .output_infos()
                .iter()
                .any(|output| output.connector == preview.settings.connector)
        {
            self.revert_display_preview();
            return;
        }
        let remaining = preview
            .deadline
            .saturating_duration_since(now)
            .as_secs()
            .max(1) as u32;
        if self.probes.system_status.display.pending_revert_seconds != Some(remaining) {
            self.probes.system_status.display.pending_revert_seconds = Some(remaining);
            self.publish_settings();
        }
    }

    fn revert_display_preview(&mut self) {
        if let Some(preview) = self.pending_display_revert.take() {
            self.probes.system_status.display.pending_revert_seconds = None;
            self.install_configuration(preview.previous);
            self.settings_revision = self.settings_revision.saturating_add(1);
            self.publish_settings();
        }
    }
}

const DISPLAY_REVERT_DURATION: std::time::Duration = std::time::Duration::from_secs(15);

pub(super) struct PendingSettings {
    origin: tessera_protocol::Origin,
    action: tessera_protocol::SettingsAction,
    reply: Option<MutationReply<tessera_protocol::SettingsReceipt>>,
}

/// Distinguish a deliberately empty mapping from the dynamic defaults.
/// In default mode publish the actual Dock edge, including live changes.
pub(super) fn hot_zone_settings(
    config: Option<&tessera_config::Config>,
    shell: &tessera_shell::Shell,
) -> tessera_desktop::hot_zone::HotZoneSettings {
    use tessera_desktop::hot_zone::HotZoneSettings;
    let policy = shell.hot_zone_policy();
    if let Some(config) = config
        && config.hot_zones.bindings.is_some()
    {
        HotZoneSettings {
            dock_position: config.dock.position,
            bindings: Some(policy.bindings.clone()),
        }
    } else {
        HotZoneSettings {
            dock_position: policy.dock_edge().unwrap_or_default(),
            bindings: None,
        }
    }
}

pub(super) fn publish_settings_parts(
    revision: u64,
    status: &tessera_shell::component::SystemStatus,
    config: Option<&tessera_config::Config>,
    shell: &mut tessera_shell::Shell,
    live: &std::sync::Arc<LiveState>,
    ipc: &Option<tessera_ipc::Server>,
) {
    let snapshot = tessera_protocol::SettingsSnapshot {
        color_theme: config.and_then(|c| c.appearance.resolved_theme),
        cast: config.map(|c| c.cast.video.clone()).unwrap_or_default(),
        receivers: status.cast.receivers.clone(),
        sounds: config.map(|c| c.sounds).unwrap_or_default(),
        hot_zones: hot_zone_settings(config, shell),
        revision,
        input: status.input.clone(),
        display: status.display.clone(),
        preferences: effective_desktop_preferences(config),
        idle: config.map(|config| config.idle).unwrap_or_default(),
        dock: config
            .map(|config| tessera_desktop::settings::DockSettings {
                minimize_animation: config.dock.minimize_animation,
            })
            .unwrap_or_default(),
        wallpaper: config
            .map(|config| tessera_desktop::settings::WallpaperSettings {
                mode: match config.wallpaper.mode {
                    tessera_config::WallpaperMode::Image => "image".into(),
                    tessera_config::WallpaperMode::Video => "video".into(),
                    tessera_config::WallpaperMode::ThreeD => "3d".into(),
                    tessera_config::WallpaperMode::Parallax => "parallax".into(),
                },
                source: config.wallpaper.source.clone(),
            })
            .unwrap_or_default(),
        material: shell.material_resolution(),
    };
    live.set_settings(snapshot.clone());
    shell.set_settings(snapshot.clone());
    publish_system_status_parts(status, shell, live, ipc);
    if let Some(ipc) = ipc {
        ipc.broadcast(tessera_protocol::Event::SettingsChanged {
            revision: snapshot.revision,
        });
    }
}
