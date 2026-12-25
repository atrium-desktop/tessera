use super::*;

impl Shell {
    /// Drain an immediate-lock request from chrome.
    pub fn take_lock(&mut self) -> bool {
        std::mem::take(&mut self.events.lock)
    }

    /// Replace the host's snapshot of live toplevels.
    ///
    /// Identity and membership changes always invalidate chrome. Placement
    /// changes also invalidate any component that declared
    /// [`Chrome::invalidates_on_window_move`] (e.g., an active overview).
    pub fn set_windows(
        &mut self,
        windows: Vec<Window>,
        identity_changed: bool,
        membership_changed: bool,
    ) {
        self.windows = windows;
        if identity_changed
            || self
                .components
                .iter()
                .any(|c| c.invalidates_on_window_move())
        {
            self.dirty = true;
        }
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::Windows {
                windows: &self.windows,
                identity_changed,
                membership_changed,
            });
        }
    }

    /// Replace the host's workspace-global snapshot of live toplevels.
    pub fn set_all_windows(
        &mut self,
        windows: Vec<Window>,
        identity_changed: bool,
        membership_changed: bool,
    ) {
        self.all_windows = windows;
        if identity_changed {
            self.dirty = true;
        }
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::AllWindows {
                windows: &self.all_windows,
                identity_changed,
                membership_changed,
            });
        }
    }

    /// Adopt the server-resolved output space use for this frame (ADR-0183).
    pub fn set_space_use(&mut self, space_use: tessera_desktop::window::SpaceUse) {
        if self.space_use != space_use {
            self.space_use = space_use;
            self.dirty = true;
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::SpaceUse(space_use));
            }
        }
    }

    /// Replace the host's workspace snapshot.
    pub fn set_workspaces(&mut self, workspaces: WorkspaceSnapshot) {
        if self.workspaces != workspaces {
            self.workspaces = workspaces;
            self.dirty = true;
        }
    }

    /// Drain the surface id of the window a component asked to focus.
    pub fn take_clicked_window(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.events.clicked.take()
    }

    /// Drain ordered window actions emitted by chrome menus.
    pub fn take_window_actions(&mut self) -> Vec<WindowAction> {
        std::mem::take(&mut self.events.window_actions)
    }

    /// Drain the desktop entry chrome asked to launch.
    pub fn take_spawn(&mut self) -> Option<Entry> {
        self.events.spawn.take()
    }

    /// Drain the compositor-owned built-in application requested this frame.
    pub fn take_open_builtin(&mut self) -> Option<BuiltInApplication> {
        self.events.open_builtin.take()
    }

    /// Replace the normalized system snapshot and notify chrome.
    pub fn set_system_status(&mut self, status: SystemStatus) {
        if self.system_status != status {
            self.system_status = status;
            self.dirty = true;
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::SystemStatus(&self.system_status));
            }
        }
    }

    /// Publish one just-posted notification to transient presenters (ADR-0297).
    pub fn post_notification(&mut self, notification: &tessera_desktop::notify::Notification) {
        self.dirty = true;
        if self
            .components
            .iter()
            .any(|c| c.suppresses_notification_banners())
        {
            return;
        }
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::Notification(notification));
        }
    }

    /// Dismiss transient notification banners whenever a component is
    /// presenting retained notification history.
    pub fn dismiss_banners_if_suppressed(&mut self) {
        if self
            .components
            .iter()
            .any(|c| c.suppresses_notification_banners())
        {
            self.dirty = true;
            for component in &mut self.components {
                component.update(ChromeUpdate::DismissBanners);
            }
        }
    }

    /// Replace the persistent-settings snapshot and notify chrome.
    pub fn set_settings(&mut self, snapshot: tessera_desktop::settings::SettingsSnapshot) {
        if self.settings.as_ref() == Some(&snapshot) {
            return;
        }
        self.settings = Some(snapshot);
        self.dirty = true;
        if let Some(settings) = self.settings.as_ref() {
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::Settings(settings));
            }
        }
    }

    /// Replace the host resource-utilisation sample and notify chrome.
    pub fn set_resource_stats(&mut self, stats: ResourceStats) {
        if self.resource_stats == stats {
            return;
        }
        self.resource_stats = stats;
        self.dirty = true;
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::ResourceStats(&self.resource_stats));
        }
    }

    /// Replace the Interaction Domain authority snapshot and notify chrome.
    pub fn set_interaction_domains(&mut self, snapshot: InteractionDomainSnapshot) {
        if self.interaction_domains == snapshot {
            return;
        }
        self.interaction_domains = snapshot;
        self.dirty = true;
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::InteractionDomains(&self.interaction_domains));
        }
    }

    pub fn set_desktop_control(&mut self, active: bool) {
        self.dirty = true;
        for component in &mut self.components {
            component.update(ChromeUpdate::DesktopControl(active));
        }
    }

    /// Drain ordered system mutations requested by chrome.
    pub fn take_system_actions(&mut self) -> Vec<SystemAction> {
        std::mem::take(&mut self.events.system_actions)
    }

    /// Drain persistent-settings mutations requested by chrome.
    pub fn take_settings_actions(
        &mut self,
    ) -> Vec<(Option<u64>, tessera_desktop::settings::SettingsAction)> {
        std::mem::take(&mut self.events.settings_actions)
    }

    /// Drain notification dismissals requested by chrome.
    pub fn take_dismissed_notifications(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.events.dismissed_notifications)
    }

    /// Drain a pending clipboard copy request from chrome.
    pub fn take_clipboard_copy(&mut self) -> Option<String> {
        self.events.clipboard_copy.take()
    }

    pub fn hot_zone_policy(&self) -> &tessera_desktop::hot_zone::HotZonePolicy {
        &self.hot_zones
    }

    pub fn set_hot_zones(&mut self, policy: tessera_desktop::hot_zone::HotZonePolicy) {
        if self.hot_zones == policy {
            return;
        }
        self.hot_zones = policy;
        let update = ChromeUpdate::HotZones(&self.hot_zones);
        for component in &mut self.components {
            component.update(update);
        }
        self.dirty = true;
    }

    /// Whether any hosted component suppresses edge Hot Zones (e.g., an
    /// expanded dock).
    #[must_use]
    pub fn dock_expanded(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.suppresses_edge_hot_zones())
    }

    /// Whether any hosted immersive surface is open or animating.
    #[must_use]
    pub fn immersive_active(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.immersive_active())
    }

    /// Report whether an immersive surface hosted by another process owns the
    /// output (ADR-0297), so edge chrome stands down as for a hosted one.
    pub fn set_immersive_elsewhere(&mut self, immersive: bool) {
        if self.immersive_elsewhere != immersive {
            self.immersive_elsewhere = immersive;
            self.dirty = true;
        }
    }

    /// Report whether a dock hosted by another process is shown (ADR-0297).
    pub fn set_dock_expanded_elsewhere(&mut self, expanded: bool) {
        if self.dock_expanded_elsewhere != expanded {
            self.dock_expanded_elsewhere = expanded;
            self.dirty = true;
        }
    }

    /// Whether a hosted freeze-exclusive surface is active (e.g., Aperture).
    #[must_use]
    pub fn freeze_exclusive_active(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.freeze_exclusive_active())
    }

    /// Whether any exclusive presentation (consent barrier or switcher) owns the chrome band.
    #[must_use]
    pub fn exclusive_presentation_active(&self) -> bool {
        max_exclusivity(&self.components) >= ChromeExclusivity::Exclusive
    }

    /// Whether pointer input to edge Hot Zones is currently suppressed by a
    /// modal, frozen, exclusive, or immersive surface.
    #[must_use]
    pub fn hot_zones_suppressed(&self) -> bool {
        self.aperture_freeze
            || self.immersive_elsewhere
            || max_exclusivity(&self.components) >= ChromeExclusivity::Modal
            || self.components.iter().any(|c| c.immersive_active())
    }

    /// Force every active high-priority modal overlay to its safe-negative
    /// exit: the compositor panic chord (`Ctrl+Alt+Escape`).
    pub fn dismiss_modal_overlays(&mut self) {
        self.broadcast_command(ChromeCommand::DismissModal);
    }

    /// Close all currently open immersive surfaces so another surface can take
    /// exclusive focus cleanly.
    pub fn close_immersive(&mut self) {
        self.broadcast_command(ChromeCommand::CloseImmersive);
    }

    /// Hold or release the display freeze. While held, `Shell` renders only
    /// privacy indicators and freeze-exclusive surfaces.
    pub fn set_aperture_freeze(&mut self, frozen: bool) {
        if self.aperture_freeze != frozen {
            self.aperture_freeze = frozen;
            self.dirty = true;
        }
    }

    /// Whether the display freeze is currently held.
    #[must_use]
    pub fn aperture_freeze(&self) -> bool {
        self.aperture_freeze
    }
}
