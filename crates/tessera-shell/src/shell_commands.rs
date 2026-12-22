use super::*;

impl Shell {
    /// Whether any component requested the session to quit this frame.
    pub fn should_quit(&self) -> bool {
        self.events.quit
    }

    /// Drain an immediate-lock request from the chrome (the Control Center's
    /// Lock now row). The main loop feeds it to `IdleProcess::lock_now`.
    pub fn take_lock(&mut self) -> bool {
        std::mem::take(&mut self.events.lock)
    }

    /// Replace the host's snapshot of live toplevels.
    ///
    /// Identity and membership changes always invalidate chrome. Placement
    /// changes also invalidate an open or closing vista, whose anchors
    /// follow those positions. Ordinary desktop drags avoid a shell rebuild.
    pub fn set_windows(
        &mut self,
        windows: Vec<Window>,
        identity_changed: bool,
        membership_changed: bool,
    ) {
        self.windows = windows;
        if identity_changed || self.vista_active() || self.vista_progress() > 0.0 {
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

    /// Replace the host's workspace-global snapshot of live toplevels — every
    /// mapped window across all workspaces, from `server.all_windows()`. Only
    /// components with a workspace-global strip (the dock) consume it; the
    /// vista, window switcher, and other chrome keep the visible-set
    /// [`Self::set_windows`] snapshot.
    ///
    /// Same contract as [`Self::set_windows`]. The dock's strip draws one icon
    /// per window, so it must rebuild for membership and identity and must not
    /// rebuild because a window moved.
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
    ///
    /// Pushed by the composition root from `Server::space_use()`; chrome never
    /// derives it, because only the server resolves physical coverage, declared
    /// opacity, and output layout.
    pub fn set_space_use(&mut self, space_use: tessera_desktop::window::SpaceUse) {
        if self.space_use != space_use {
            self.space_use = space_use;
            self.dirty = true;
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::SpaceUse(space_use));
            }
        }
    }

    /// Replace the host's workspace snapshot. Called once per frame by the
    /// main loop with `server.workspace_snapshot()`.
    pub fn set_workspaces(&mut self, workspaces: WorkspaceSnapshot) {
        if self.workspaces != workspaces {
            self.workspaces = workspaces;
            self.dirty = true;
        }
    }

    /// Drain the surface id of the window a component asked to focus this
    /// frame, if any.
    pub fn take_clicked_window(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.events.clicked.take()
    }

    /// Drain ordered window actions emitted by application context menus.
    pub fn take_window_actions(&mut self) -> Vec<WindowAction> {
        std::mem::take(&mut self.events.window_actions)
    }

    /// Drain the mirror-guard move request of this frame, if any.
    pub fn take_mirror_move(&mut self) -> Option<MirrorMove> {
        self.events.mirror_move.take()
    }

    /// Drain the desktop entry the chrome asked to launch this frame, if any.
    /// The main loop hands it to `tessera-launch`.
    pub fn take_spawn(&mut self) -> Option<Entry> {
        self.events.spawn.take()
    }

    /// Drain the compositor-owned application requested this frame.
    pub fn take_open_builtin(&mut self) -> Option<BuiltInApplication> {
        self.events.open_builtin.take()
    }

    /// Replace the normalized system snapshot and notify interested shell
    /// applications and compact status surfaces.
    pub fn set_system_status(&mut self, status: SystemStatus) {
        if self.system_status != status {
            self.system_status = status;
            self.dirty = true;
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::SystemStatus(&self.system_status));
            }
        }
    }

    /// Publish one just-posted notification to transient presenters
    /// (ADR-0297).
    pub fn post_notification(&mut self, notification: &tessera_desktop::notify::Notification) {
        self.dirty = true;
        if self
            .components
            .iter()
            .any(|c| c.notification_center_active())
        {
            return;
        }
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::Notification(notification));
        }
    }

    /// Replace the persistent-settings snapshot and notify chrome hosting
    /// settings UI.
    ///
    /// Guarded on equality like the other snapshot setters: the host republishes
    /// this every frame from the status poller, so an unconditional dirty flag
    /// would rebuild the whole chrome scene each frame and defeat the quiescent
    /// elision that keeps a static desktop from recompiling display lists.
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

    /// Replace the host resource-utilisation sample and notify interested
    /// status surfaces.
    ///
    /// Guarded on equality: the sample arrives on a poller tick many times a
    /// second, and a `dirty` flag for an unchanged sample rebuilds every
    /// component's scene for no pixel difference.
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

    /// Replace the Interaction Domain authority snapshot and notify the vista and
    /// Agent Workspaces before their next frame.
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
        for component in &mut self.components {
            component.update(ChromeUpdate::DesktopControl(active));
        }
    }

    /// Publish one successfully applied Agent input operation to interested
    /// trusted chrome components.
    pub fn report_agent_activity(&mut self, activity: AgentActivity) {
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::AgentActivity(&activity));
        }
    }

    /// Drain ordered system mutations requested by trusted shell UI.
    pub fn take_system_actions(&mut self) -> Vec<SystemAction> {
        std::mem::take(&mut self.events.system_actions)
    }

    /// Drain persistent-settings mutations requested by compositor-owned UI.
    pub fn take_settings_actions(
        &mut self,
    ) -> Vec<(Option<u64>, tessera_desktop::settings::SettingsAction)> {
        std::mem::take(&mut self.events.settings_actions)
    }

    /// Drain ordered pin/unpin mutations requested this frame.
    pub fn take_dock_pin_actions(&mut self) -> Vec<PinAction> {
        std::mem::take(&mut self.events.dock_pin_actions)
    }

    /// Drain the pinned order committed by a dock tile drag this frame, if
    /// any. The shell process persists it in its dock state.
    pub fn take_dock_reorder(&mut self) -> Option<Vec<String>> {
        self.events.dock_reorder.take()
    }

    /// Drain the screen edge the dock was dragged to this frame, if any. The
    /// shell process persists it in its dock state.
    pub fn take_dock_position(&mut self) -> Option<tessera_desktop::dock::DockPosition> {
        self.events.dock_position.take()
    }

    /// Drain trusted Interaction Domain-management intents in UI order.
    pub fn take_interaction_domain_intents(&mut self) -> Vec<InteractionDomainIntent> {
        std::mem::take(&mut self.events.interaction_domain_intents)
    }

    /// Drain the workspace id the chrome asked to switch to this frame, if
    /// any (the workspace bar's clicked tile). The main loop forwards it to
    /// `Server::switch_workspace_to`.
    pub fn take_switch_workspace(&mut self) -> Option<tessera_desktop::workspace::WorkspaceId> {
        self.events.switch_workspace.take()
    }

    /// Drain the notification dismissals the Control Center requested.
    pub fn take_dismissed_notifications(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.events.dismissed_notifications)
    }

    /// Whether the chrome asked to toggle Pivot this frame (e.g. clicking the
    /// dock's Pivot tile).
    pub fn take_toggle_pivot(&mut self) -> bool {
        std::mem::take(&mut self.events.toggle_pivot)
    }

    /// Whether the chrome asked to open the Control Center this frame.
    pub fn take_open_control_center(&mut self) -> bool {
        std::mem::take(&mut self.events.open_control_center)
    }

    pub fn take_toggle_vista(&mut self) -> bool {
        std::mem::take(&mut self.events.toggle_vista)
    }

    /// Drain a pending clipboard copy request from chrome.
    pub fn take_clipboard_copy(&mut self) -> Option<String> {
        self.events.clipboard_copy.take()
    }

    /// Toggle vista mode on the component that owns it (M9). Mirrors
    /// [`Self::toggle_vista`]: fanned out to every component; static
    /// components ignore it.
    pub fn toggle_vista(&mut self) {
        let opening = !self.vista_active();
        if opening {
            self.broadcast_command(ChromeCommand::ClosePivot);
            self.close_sheets();
        }
        self.broadcast_command(ChromeCommand::ToggleVista);
    }

    /// Signed travel since gesture start, positive toward an open vista.
    pub fn vista_swipe(&mut self, travel: Option<f32>) {
        self.broadcast_command(ChromeCommand::VistaSwipe(travel));
    }

    /// Whether vista mode is currently open. The main loop swaps the
    /// desktop scene for the vista thumbnail grid while this holds or
    /// the reveal animation is still running (see [`Shell::vista_progress`]).
    pub fn vista_active(&self) -> bool {
        self.components.iter().any(|c| c.vista_active())
    }

    /// The vista's reveal progress (0 = hidden, 1 = fully open), the
    /// maximum across components. Drives the thumbnail pass fly-in.
    pub fn vista_progress(&self) -> f32 {
        self.components
            .iter()
            .map(|c| c.vista_progress())
            .fold(0.0_f32, f32::max)
    }

    /// A newly opened vista owns its first frame even at zero progress.
    /// Closing releases input before the final preview has left the output.
    pub fn vista_reveal(&self) -> Option<f32> {
        let progress = self.vista_progress();
        (self.vista_active() || progress > 0.001).then_some(progress)
    }

    pub fn vista_layout(&self) -> Option<std::sync::Arc<crate::layout::vista::VistaLayout>> {
        self.components.iter().find_map(|c| c.vista_layout())
    }

    /// Deliver each button change and drag sample in host event order.
    /// An uncaptured sample cancels any pending press.
    pub fn route_hot_zone_pointer(
        &mut self,
        display: (f32, f32),
        cursor: Option<(f32, f32)>,
        down: [bool; 2],
    ) {
        // A modal or frozen scene can own the same coordinate. Deliver a
        // cancellation in that case so a stale press cannot survive it.
        let cursor = cursor.filter(|_| {
            !self.screenshot_freeze
                && !self.immersive_elsewhere
                && !self.window_switcher_active()
                && !self.exclusive_presentation_active()
                && !self.components.iter().any(|c| {
                    c.modal_active() || c.vista_active() || c.pivot_active() || c.sheet_active()
                })
        });
        let command = ChromeCommand::HotZonePointer {
            display,
            cursor,
            down,
        };
        for component in &mut self.components {
            component.command(&command, &mut self.events);
        }
    }

    /// Drain a Hot Zone summon emitted this frame.
    pub fn take_hot_zone_summon(
        &mut self,
    ) -> Option<(
        tessera_desktop::hot_zone::HotZonePlace,
        tessera_desktop::hot_zone::HotZoneTarget,
    )> {
        self.events.hot_zone_summons.pop_front()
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

    /// Pin the Skylight card open, or close it if it is pinned (ADR-0312).
    pub fn toggle_skylight(&mut self) {
        self.broadcast_command(ChromeCommand::ToggleSkylight);
        self.dirty = true;
    }

    /// Pin the Skylight card open (ADR-0312).
    pub fn open_skylight(&mut self) {
        self.broadcast_command(ChromeCommand::OpenSkylight);
        self.dirty = true;
    }

    /// Close the Skylight card (ADR-0312).
    pub fn close_skylight(&mut self) {
        self.broadcast_command(ChromeCommand::CloseSkylight);
        self.dirty = true;
    }

    /// Whether a hosted dock is shown on its edge.
    #[must_use]
    pub fn dock_expanded(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.dock_expanded())
    }

    /// Whether a hosted immersive surface (Pivot or either sheet) is open
    /// or animating.
    #[must_use]
    pub fn immersive_active(&self) -> bool {
        self.components
            .iter()
            .any(|c| c.pivot_active() || c.sheet_active())
    }

    /// Report whether an immersive surface hosted by another process owns
    /// the output (ADR-0297), so edge chrome stands down as for a hosted one.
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

    /// Summon the Dock on the given edge via its Hot Zone.
    pub fn summon_dock(&mut self, edge: tessera_desktop::dock::DockPosition) {
        self.broadcast_command(ChromeCommand::SummonDock(edge));
        self.dirty = true;
    }

    /// Show quick settings. Repeated hot-zone activation preserves the current detail page.
    pub fn open_control_center(&mut self) {
        self.present_sheet(ChromeCommand::OpenControlCenter);
    }

    fn present_sheet(&mut self, command: ChromeCommand<'_>) {
        if !self.sheet_active() {
            self.broadcast_command(ChromeCommand::ClosePivot);
            self.broadcast_command(ChromeCommand::CloseVista);
        }
        self.broadcast_command(command);
        self.dismiss_banners_in_history();
    }

    pub(super) fn dismiss_banners_in_history(&mut self) {
        if self
            .components
            .iter()
            .any(|c| c.notification_center_active())
        {
            for component in &mut self.components {
                component.update(ChromeUpdate::DismissBanners);
            }
        }
    }

    pub fn open_notifications(&mut self) {
        self.present_sheet(ChromeCommand::OpenNotifications);
    }

    pub fn toggle_notifications(&mut self) {
        self.present_sheet(ChromeCommand::ToggleNotifications);
    }

    pub fn close_notifications(&mut self) {
        self.broadcast_command(ChromeCommand::CloseNotifications);
    }

    /// Dismiss either sheet when another modal takes over.
    pub(super) fn close_sheets(&mut self) {
        self.close_control_center();
        self.close_notifications();
    }

    pub fn close_control_center(&mut self) {
        self.broadcast_command(ChromeCommand::CloseControlCenter);
    }

    /// Whether Pivot is open or animating.
    #[must_use]
    pub fn pivot_active(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.pivot_active())
    }

    /// Open Pivot if it is closed.
    pub fn open_pivot(&mut self) {
        if !self.pivot_active() {
            self.toggle_pivot();
        }
    }

    /// Close Pivot if it is open.
    pub fn close_pivot(&mut self) {
        self.broadcast_command(ChromeCommand::ClosePivot);
    }

    pub fn toggle_control_center(&mut self) {
        self.present_sheet(ChromeCommand::ToggleControlCenter);
    }

    /// Whether Control Center or Notifications owns the grab.
    pub fn sheet_active(&self) -> bool {
        self.components.iter().any(|c| c.sheet_active())
    }

    /// Whether the control center is currently open.
    pub fn control_center_active(&self) -> bool {
        self.components.iter().any(|c| c.control_center_active())
    }

    /// Open the compositor-owned Super+Tab preview strip.
    pub fn start_window_switcher(&mut self) {
        self.broadcast_command(ChromeCommand::StartWindowSwitcher);
    }

    /// Advance the switcher once and return the exact layout shared by the
    /// compositor's live-preview pass and shell chrome.
    /// Test-only: the window switcher's own animation state.
    #[cfg(test)]
    pub fn presentation_command_probe(
        &self,
    ) -> Option<(
        bool,
        bool,
        Option<tessera_desktop::window::WindowId>,
        f32,
        bool,
    )> {
        self.components
            .iter()
            .find_map(|component| component.window_switcher_probe())
    }

    pub fn prepare_window_switcher(
        &mut self,
        input: &Input,
        display: tessera_primitives::Rect,
        windows: &[Window],
        order: &[tessera_desktop::window::WindowId],
        selected: Option<tessera_desktop::window::WindowId>,
    ) -> Option<WindowSwitcherPresentation> {
        let was_active = self.window_switcher_active();
        let presentation = self.components.iter_mut().find_map(|component| {
            component.prepare_window_switcher(input, display, windows, order, selected)
        });
        if was_active != self.window_switcher_active() {
            self.dirty = true;
        }
        presentation
    }

    /// Close the preview strip after the held Super modifier is released.
    pub fn finish_window_switcher(&mut self) {
        self.broadcast_command(ChromeCommand::FinishWindowSwitcher);
    }

    /// Whether the Super+Tab preview strip is active.
    pub fn window_switcher_active(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.window_switcher_active())
    }

    pub(crate) fn exclusive_presentation_active(&self) -> bool {
        self.components
            .iter()
            .any(|component| component.exclusive_presentation_active())
    }

    /// Window id the vista asked to focus this frame, if any.
    pub fn take_vista_pick(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.events.vista_pick.take()
    }

    /// Window clicked in the held-modifier switcher, if any.
    pub fn take_window_switcher_pick(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.events.window_switcher_pick.take()
    }

    /// Whether a click-away dismissed the window switcher this frame.
    pub fn take_window_switcher_cancel(&mut self) -> bool {
        std::mem::take(&mut self.events.window_switcher_cancel)
    }

    /// Workspace id the vista's rail asked to switch to, if any.
    pub fn take_vista_switch(&mut self) -> Option<tessera_desktop::workspace::WorkspaceId> {
        self.events.vista_switch.take()
    }

    /// Open the screenshot region selector. No-op if no selector component is
    /// registered.
    pub fn start_screenshot(&mut self) {
        self.broadcast_command(ChromeCommand::OpenBuiltIn(
            tessera_desktop::app::BuiltInApplication::ScreenshotSelector,
        ));
    }

    /// Create the screen annotation glass or toggle between Editing and Pinned
    /// passthrough modes (ADR-0316).
    pub fn toggle_annotation(&mut self) {
        self.broadcast_command(ChromeCommand::Annotation(crate::AnnotationAction::Toggle));
    }

    /// Clear all strokes and text notes from the screen annotation glass
    /// without destroying it (ADR-0316).
    pub fn clear_annotation(&mut self) {
        self.broadcast_command(ChromeCommand::Annotation(crate::AnnotationAction::Clear));
    }

    /// Destroy the screen annotation glass and release all annotations
    /// (ADR-0316).
    pub fn destroy_annotation(&mut self) {
        self.broadcast_command(ChromeCommand::Annotation(crate::AnnotationAction::Destroy));
    }

    /// Open an interactive frozen-frame picker session (`Region` or `Pixel`).
    pub fn start_pick(&mut self, mode: PickerMode) {
        self.broadcast_command(ChromeCommand::StartPick(mode));
    }

    /// Open Vista in live three-tier ScreenCast pick mode (`Window`, `Output`,
    /// or `Workspace`) without freezing the desktop.
    pub fn start_vista_pick(&mut self, mode: crate::component::VistaPickMode) {
        self.broadcast_command(ChromeCommand::ClosePivot);
        self.close_sheets();
        self.broadcast_command(ChromeCommand::StartVistaPick(mode));
    }

    /// Force-close any IPC picker session (frozen screenshot picker or Vista
    /// pick mode); the Print-key flow is unaffected.
    pub fn cancel_pick(&mut self) {
        self.broadcast_command(ChromeCommand::CancelPick);
        self.broadcast_command(ChromeCommand::CancelVistaPick);
    }

    /// Region the screenshot selector asked to capture this frame, if any.
    pub fn take_screenshot_region(&mut self) -> Option<tessera_primitives::Rect> {
        self.events.screenshot_region.take()
    }

    /// Point the pixel picker was clicked at this frame, if any (ADR-0054).
    pub fn take_picked_point(&mut self) -> Option<tessera_primitives::Point> {
        self.events.picked_point.take()
    }

    /// Window id picked in Vista pick mode this frame, if any.
    pub fn take_picked_window(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.events.picked_window.take()
    }

    /// Workspace id picked in Vista pick mode this frame, if any.
    pub fn take_picked_workspace(&mut self) -> Option<tessera_desktop::workspace::WorkspaceId> {
        self.events.picked_workspace.take()
    }

    /// Whether the window-picker user chose the whole output this frame.
    pub fn take_pick_output(&mut self) -> bool {
        std::mem::take(&mut self.events.pick_output)
    }

    /// Drain the connector the output picker was clicked on this frame, if
    /// any (version 29, ADR-0128).
    pub fn take_picked_output(&mut self) -> Option<String> {
        self.events.picked_output.take()
    }

    /// Whether an IPC picker session was dismissed without a pick this frame.
    pub fn take_pick_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.events.pick_cancelled)
    }

    /// Open the user-consent application picker for a `PickApp` IPC request.
    /// No-op if no app-picker component is registered.
    pub fn start_app_pick(&mut self, params: AppPickParams) {
        self.broadcast_command(ChromeCommand::StartAppPick(&params));
    }

    /// Force-close the app picker (requester gone: lock, timeout,
    /// disconnect).
    pub fn cancel_app_pick(&mut self) {
        self.broadcast_command(ChromeCommand::CancelAppPick);
    }

    /// Whether the app picker is currently open.
    pub fn app_pick_active(&self) -> bool {
        self.components.iter().any(|c| c.app_pick_active())
    }

    /// The desktop file id the app picker confirmed this frame, if any.
    pub fn take_app_pick_confirmed(&mut self) -> Option<String> {
        self.events.app_pick_confirmed.take()
    }

    /// Whether the app picker was dismissed without a pick this frame.
    pub fn take_app_pick_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.events.app_pick_cancelled)
    }

    /// Open the masked secret prompt for a `PromptSecret` IPC request.
    /// No-op if no secret-prompt component is registered.
    pub fn start_secret_prompt(&mut self, params: SecretPromptParams) {
        self.broadcast_command(ChromeCommand::StartSecretPrompt(&params));
    }

    /// Force-close the secret prompt (requester gone: lock, timeout,
    /// disconnect).
    pub fn cancel_secret_prompt(&mut self) {
        self.broadcast_command(ChromeCommand::CancelSecretPrompt);
    }

    /// Whether the secret prompt is currently open.
    pub fn secret_prompt_active(&self) -> bool {
        self.components.iter().any(|c| c.secret_prompt_active())
    }

    /// The secret value the prompt confirmed this frame, if any.
    pub fn take_secret_prompt_confirmed(&mut self) -> Option<String> {
        self.events.secret_prompt_confirmed.take()
    }

    /// Whether the secret prompt was dismissed without a secret this frame.
    pub fn take_secret_prompt_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.events.secret_prompt_cancelled)
    }

    /// Open the yes/no confirmation dialog for a `PickConfirm` IPC request.
    /// No-op if no confirmation component is registered.
    pub fn start_confirm_pick(&mut self, params: ConfirmPickParams) {
        self.broadcast_command(ChromeCommand::StartConfirmPick(&params));
    }

    /// Force-close the confirmation dialog (requester gone: lock, timeout,
    /// disconnect).
    pub fn cancel_confirm_pick(&mut self) {
        self.broadcast_command(ChromeCommand::CancelConfirmPick);
    }

    /// Whether the confirmation dialog is currently open.
    pub fn confirm_pick_active(&self) -> bool {
        self.components.iter().any(|c| c.confirm_pick_active())
    }

    /// The answer the user gave at the confirmation dialog this frame, if
    /// any.
    pub fn take_confirm_pick_answered(&mut self) -> Option<ConfirmAnswer> {
        self.events.confirm_pick_answered.take()
    }

    /// Open the capability-borrowing checklist for a `PairAgent` IPC
    /// request. No-op if no capability-prompt component is registered.
    pub fn start_capability_pick(&mut self, params: CapabilityPickParams) {
        self.broadcast_command(ChromeCommand::StartCapabilityPick(&params));
    }

    /// Force-close the capability checklist (requester gone: lock, timeout,
    /// disconnect).
    pub fn cancel_capability_pick(&mut self) {
        self.broadcast_command(ChromeCommand::CancelCapabilityPick);
    }

    /// Whether the capability checklist is currently open.
    pub fn capability_pick_active(&self) -> bool {
        self.components.iter().any(|c| c.capability_pick_active())
    }

    /// The checklist answer the user gave this frame, if any (`approved`
    /// carries the checked group keys; `None` = denied).
    pub fn take_capability_pick_answered(&mut self) -> Option<CapabilityPickResult> {
        self.events.capability_pick_answered.take()
    }

    /// Open or update the low-battery alert. Compositor-owned: dismissal
    /// produces no answer event. No-op if no battery-alert component is
    /// registered.
    pub fn start_battery_alert(&mut self, params: BatteryAlertParams) {
        self.broadcast_command(ChromeCommand::StartBatteryAlert(&params));
    }

    /// Force-close the low-battery alert.
    /// Raise a transient system OSD, replacing whatever reading is on screen.
    pub fn show_osd(&mut self, params: OsdParams) {
        self.broadcast_command(ChromeCommand::ShowOsd(&params));
    }

    /// Whether a transient system OSD is currently visible.
    #[must_use]
    pub fn osd_active(&self) -> bool {
        self.components.iter().any(|c| c.osd_active())
    }

    pub fn cancel_battery_alert(&mut self) {
        self.broadcast_command(ChromeCommand::CancelBatteryAlert);
    }

    /// Force every active high-priority modal overlay to its safe-negative
    /// exit: the compositor panic chord (`Ctrl+Alt+Escape`). Components
    /// answer through their normal cancellation events, so waiting IPC
    /// requests resolve exactly as if the user had pressed `Escape`.
    pub fn dismiss_modal_overlays(&mut self) {
        self.broadcast_command(ChromeCommand::DismissModal);
    }

    /// Whether the low-battery alert is currently open.
    pub fn battery_alert_active(&self) -> bool {
        self.components.iter().any(|c| c.battery_alert_active())
    }

    /// Whether the screenshot selector is currently active.
    pub fn screenshot_active(&self) -> bool {
        self.components.iter().any(|c| c.screenshot_active())
    }

    /// Hold or release the screenshot freeze. While held, `Chrome::render`
    /// draws only the screenshot selector; every other component is part of
    /// the frozen snapshot the compositor presents underneath.
    pub fn set_screenshot_freeze(&mut self, frozen: bool) {
        if self.screenshot_freeze != frozen {
            self.screenshot_freeze = frozen;
            self.dirty = true;
        }
    }
}
