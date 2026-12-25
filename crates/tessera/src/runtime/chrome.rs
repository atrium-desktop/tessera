//! Compositor-owned chrome orchestration over [`tessera_shell::Shell`]
//! (ADR-0297, ADR-0349).
//!
//! `tessera-shell` is a component-agnostic chrome host. This extension trait
//! provides the typed surface operations the `tessera` compositor runtime uses
//! to drive the components registered from `tessera-shell-compositor`.

use std::sync::Arc;

use tessera_desktop::hot_zone::{HotZonePlace, HotZoneTarget};
use tessera_desktop::window::{Window, WindowId};
use tessera_desktop::workspace::WorkspaceId;
use tessera_primitives::{Point, Rect};
use tessera_shell::Shell;
use tessera_shell::component::Input;
use tessera_shell_compositor::layout::vista::VistaLayout;
use tessera_shell_compositor::{
    AgentActivity, AgentFeedback, Aperture, AppPickParams, AppPicker, CapabilityPickParams,
    CapabilityPickResult, CapabilityPrompt, ConfirmAnswer, ConfirmPickParams, ConfirmPrompt,
    ControlledWindowGuard, HotZones, Ink, InkAction, InkStroke, InteractionDomainIntent,
    MirrorMove, PickerMode, Reel, ReelPresentation, SecretPrompt, SecretPromptParams, Vista,
    VistaPickMode,
};

pub(super) trait CompositorChrome {
    // ── Vista ───────────────────────────────────────────────────────────
    fn toggle_vista(&mut self);
    fn vista_swipe(&mut self, travel: Option<f32>);
    fn vista_active(&self) -> bool;
    fn vista_progress(&self) -> f32;
    fn vista_reveal(&self) -> Option<f32>;
    fn vista_layout(&self) -> Option<Arc<VistaLayout>>;
    fn take_vista_pick(&mut self) -> Option<WindowId>;
    fn take_vista_switch(&mut self) -> Option<WorkspaceId>;
    fn start_vista_pick(&mut self, mode: VistaPickMode);
    fn take_picked_window(&mut self) -> Option<WindowId>;
    fn take_picked_workspace(&mut self) -> Option<WorkspaceId>;
    fn take_pick_output(&mut self) -> bool;
    fn take_picked_output(&mut self) -> Option<String>;
    fn take_interaction_domain_intents(&mut self) -> Vec<InteractionDomainIntent>;

    // ── Reel ────────────────────────────────────────────────────────────
    fn start_reel(&mut self);
    fn finish_reel(&mut self);
    fn reel_active(&self) -> bool;
    fn prepare_reel(
        &mut self,
        input: &Input,
        display: Rect,
        windows: &[Window],
        order: &[WindowId],
        selected: Option<WindowId>,
    ) -> Option<ReelPresentation>;
    fn take_reel_pick(&mut self) -> Option<WindowId>;
    fn take_reel_cancel(&mut self) -> bool;

    // ── Aperture & IPC Pick ─────────────────────────────────────────────
    fn start_aperture(&mut self);
    fn aperture_active(&self) -> bool;
    fn start_pick(&mut self, mode: PickerMode);
    fn cancel_pick(&mut self);
    fn take_aperture_region(&mut self) -> Option<Rect>;
    fn take_picked_point(&mut self) -> Option<Point>;
    fn take_pick_cancelled(&mut self) -> bool;

    // ── Ink ─────────────────────────────────────────────────────────────
    fn toggle_ink(&mut self);
    fn clear_ink(&mut self);
    fn destroy_ink(&mut self);
    fn ink_active(&self) -> bool;
    fn ink_revision(&self) -> u64;
    fn ink_strokes(&self) -> Vec<InkStroke>;

    // ── Trusted Prompts ─────────────────────────────────────────────────
    fn start_app_pick(&mut self, params: AppPickParams);
    fn cancel_app_pick(&mut self);
    fn app_pick_active(&self) -> bool;
    fn take_app_pick_confirmed(&mut self) -> Option<String>;
    fn take_app_pick_cancelled(&mut self) -> bool;

    fn start_secret_prompt(&mut self, params: SecretPromptParams);
    fn cancel_secret_prompt(&mut self);
    fn secret_prompt_active(&self) -> bool;
    fn take_secret_prompt_confirmed(&mut self) -> Option<String>;
    fn take_secret_prompt_cancelled(&mut self) -> bool;

    fn start_confirm_pick(&mut self, params: ConfirmPickParams);
    fn cancel_confirm_pick(&mut self);
    fn confirm_pick_active(&self) -> bool;
    fn take_confirm_pick_answered(&mut self) -> Option<ConfirmAnswer>;

    fn start_capability_pick(&mut self, params: CapabilityPickParams);
    fn cancel_capability_pick(&mut self);
    fn capability_pick_active(&self) -> bool;
    fn take_capability_pick_answered(&mut self) -> Option<CapabilityPickResult>;

    // ── Hot Zones & Agent Surfaces ──────────────────────────────────────
    fn route_hot_zone_pointer(
        &mut self,
        display: (f32, f32),
        cursor: Option<(f32, f32)>,
        down: [bool; 2],
    );
    fn take_hot_zone_summon(&mut self) -> Option<(HotZonePlace, HotZoneTarget)>;
    fn report_agent_activity(&mut self, activity: AgentActivity);
    fn take_mirror_move(&mut self) -> Option<MirrorMove>;
}

impl CompositorChrome for Shell {
    fn toggle_vista(&mut self) {
        let opening = !self.vista_active();
        if opening {
            self.close_immersive();
        }
        self.with_component_mut::<Vista, _>(Vista::toggle);
    }

    fn vista_swipe(&mut self, travel: Option<f32>) {
        self.with_component_mut::<Vista, _>(|vista| vista.swipe(travel));
    }

    fn vista_active(&self) -> bool {
        self.component::<Vista>().is_some_and(Vista::is_active)
    }

    fn vista_progress(&self) -> f32 {
        self.component::<Vista>()
            .and_then(Vista::reveal)
            .unwrap_or(0.0)
    }

    fn vista_reveal(&self) -> Option<f32> {
        self.component::<Vista>().and_then(Vista::reveal)
    }

    fn vista_layout(&self) -> Option<Arc<VistaLayout>> {
        self.component::<Vista>().map(Vista::layout)
    }

    fn take_vista_pick(&mut self) -> Option<WindowId> {
        self.component_mut::<Vista>().and_then(Vista::take_pick)
    }

    fn take_vista_switch(&mut self) -> Option<WorkspaceId> {
        self.component_mut::<Vista>().and_then(Vista::take_switch)
    }

    fn start_vista_pick(&mut self, mode: VistaPickMode) {
        self.close_immersive();
        self.with_component_mut::<Vista, _>(|vista| vista.start_pick(mode));
    }

    fn take_picked_window(&mut self) -> Option<WindowId> {
        self.component_mut::<Vista>()
            .and_then(Vista::take_picked_window)
    }

    fn take_picked_workspace(&mut self) -> Option<WorkspaceId> {
        self.component_mut::<Vista>()
            .and_then(Vista::take_picked_workspace)
    }

    fn take_pick_output(&mut self) -> bool {
        self.component_mut::<Vista>()
            .is_some_and(Vista::take_pick_output)
    }

    fn take_picked_output(&mut self) -> Option<String> {
        self.component_mut::<Vista>()
            .and_then(Vista::take_picked_output)
    }

    fn take_interaction_domain_intents(&mut self) -> Vec<InteractionDomainIntent> {
        self.component_mut::<Vista>()
            .map(Vista::take_interaction_domain_intents)
            .unwrap_or_default()
    }

    fn start_reel(&mut self) {
        self.with_component_mut::<Reel, _>(Reel::start);
    }

    fn finish_reel(&mut self) {
        self.with_component_mut::<Reel, _>(Reel::finish);
    }

    fn reel_active(&self) -> bool {
        self.component::<Reel>().is_some_and(Reel::is_active)
    }

    fn prepare_reel(
        &mut self,
        input: &Input,
        display: Rect,
        windows: &[Window],
        order: &[WindowId],
        selected: Option<WindowId>,
    ) -> Option<ReelPresentation> {
        let was_active = self.reel_active();
        let presentation = self
            .component_mut::<Reel>()
            .and_then(|reel| reel.prepare(input, display, windows, order, selected));
        if was_active != self.reel_active() {
            self.mark_dirty();
        }
        presentation
    }

    fn take_reel_pick(&mut self) -> Option<WindowId> {
        self.component_mut::<Reel>().and_then(Reel::take_pick)
    }

    fn take_reel_cancel(&mut self) -> bool {
        self.component_mut::<Reel>().is_some_and(Reel::take_cancel)
    }

    fn start_aperture(&mut self) {
        self.with_component_mut::<Aperture, _>(Aperture::start);
    }

    fn aperture_active(&self) -> bool {
        self.component::<Aperture>()
            .is_some_and(Aperture::is_active)
    }

    fn start_pick(&mut self, mode: PickerMode) {
        self.with_component_mut::<Aperture, _>(|aperture| aperture.start_pick(mode));
    }

    fn cancel_pick(&mut self) {
        self.with_component_mut::<Aperture, _>(Aperture::cancel_pick);
        self.with_component_mut::<Vista, _>(Vista::cancel_pick);
    }

    fn take_aperture_region(&mut self) -> Option<Rect> {
        self.component_mut::<Aperture>()
            .and_then(Aperture::take_region)
    }

    fn take_picked_point(&mut self) -> Option<Point> {
        self.component_mut::<Aperture>()
            .and_then(Aperture::take_picked_point)
    }

    fn take_pick_cancelled(&mut self) -> bool {
        let from_aperture = self
            .component_mut::<Aperture>()
            .is_some_and(Aperture::take_pick_cancelled);
        let from_vista = self
            .component_mut::<Vista>()
            .is_some_and(Vista::take_pick_cancelled);
        from_aperture || from_vista
    }

    fn toggle_ink(&mut self) {
        self.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
    }

    fn clear_ink(&mut self) {
        self.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Clear));
    }

    fn destroy_ink(&mut self) {
        self.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Destroy));
    }

    fn ink_active(&self) -> bool {
        self.component::<Ink>().is_some_and(Ink::is_active)
    }

    fn ink_revision(&self) -> u64 {
        self.component::<Ink>().map_or(0, Ink::revision)
    }

    fn ink_strokes(&self) -> Vec<InkStroke> {
        self.component::<Ink>()
            .map(Ink::visible_strokes)
            .unwrap_or_default()
    }

    fn start_app_pick(&mut self, params: AppPickParams) {
        self.with_component_mut::<AppPicker, _>(|picker| picker.start(params));
    }

    fn cancel_app_pick(&mut self) {
        self.with_component_mut::<AppPicker, _>(AppPicker::force_cancel);
    }

    fn app_pick_active(&self) -> bool {
        self.component::<AppPicker>()
            .is_some_and(AppPicker::is_active)
    }

    fn take_app_pick_confirmed(&mut self) -> Option<String> {
        self.component_mut::<AppPicker>()
            .and_then(AppPicker::take_confirmed)
    }

    fn take_app_pick_cancelled(&mut self) -> bool {
        self.component_mut::<AppPicker>()
            .is_some_and(AppPicker::take_cancelled)
    }

    fn start_secret_prompt(&mut self, params: SecretPromptParams) {
        self.with_component_mut::<SecretPrompt, _>(|prompt| prompt.start(params));
    }

    fn cancel_secret_prompt(&mut self) {
        self.with_component_mut::<SecretPrompt, _>(SecretPrompt::force_cancel);
    }

    fn secret_prompt_active(&self) -> bool {
        self.component::<SecretPrompt>()
            .is_some_and(SecretPrompt::is_active)
    }

    fn take_secret_prompt_confirmed(&mut self) -> Option<String> {
        self.component_mut::<SecretPrompt>()
            .and_then(SecretPrompt::take_confirmed)
    }

    fn take_secret_prompt_cancelled(&mut self) -> bool {
        self.component_mut::<SecretPrompt>()
            .is_some_and(SecretPrompt::take_cancelled)
    }

    fn start_confirm_pick(&mut self, params: ConfirmPickParams) {
        self.with_component_mut::<ConfirmPrompt, _>(|prompt| prompt.start(params));
    }

    fn cancel_confirm_pick(&mut self) {
        self.with_component_mut::<ConfirmPrompt, _>(ConfirmPrompt::force_cancel);
    }

    fn confirm_pick_active(&self) -> bool {
        self.component::<ConfirmPrompt>()
            .is_some_and(ConfirmPrompt::is_active)
    }

    fn take_confirm_pick_answered(&mut self) -> Option<ConfirmAnswer> {
        self.component_mut::<ConfirmPrompt>()
            .and_then(ConfirmPrompt::take_answered)
    }

    fn start_capability_pick(&mut self, params: CapabilityPickParams) {
        self.with_component_mut::<CapabilityPrompt, _>(|prompt| prompt.start(params));
    }

    fn cancel_capability_pick(&mut self) {
        self.with_component_mut::<CapabilityPrompt, _>(CapabilityPrompt::force_cancel);
    }

    fn capability_pick_active(&self) -> bool {
        self.component::<CapabilityPrompt>()
            .is_some_and(CapabilityPrompt::is_active)
    }

    fn take_capability_pick_answered(&mut self) -> Option<CapabilityPickResult> {
        self.component_mut::<CapabilityPrompt>()
            .and_then(CapabilityPrompt::take_answered)
    }

    fn route_hot_zone_pointer(
        &mut self,
        display: (f32, f32),
        cursor: Option<(f32, f32)>,
        down: [bool; 2],
    ) {
        let cursor = cursor.filter(|_| !self.hot_zones_suppressed());
        if let Some(hot_zones) = self.component_mut::<HotZones>() {
            hot_zones.route_pointer(display, cursor, down);
        }
    }

    fn take_hot_zone_summon(&mut self) -> Option<(HotZonePlace, HotZoneTarget)> {
        self.component_mut::<HotZones>()
            .and_then(HotZones::take_summon)
    }

    fn report_agent_activity(&mut self, activity: AgentActivity) {
        self.with_component_mut::<AgentFeedback, _>(|feedback| feedback.report_activity(&activity));
    }

    fn take_mirror_move(&mut self) -> Option<MirrorMove> {
        self.component_mut::<ControlledWindowGuard>()
            .and_then(ControlledWindowGuard::take_mirror_move)
    }
}
