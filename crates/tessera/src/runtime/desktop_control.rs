//! The presentation thread owns admission, scene validation and delivery.
//! IPC owns authentication and the blocking consent dialog.
use super::*;
use std::time::{Duration, Instant};
use tessera_primitives::input::{InputEvent, SyntheticInputAction};
use tessera_primitives::{Point, WindowId};
use tessera_protocol::{
    ActorInputAction, DesktopAction, DesktopObservation, DesktopReport, DesktopState,
    ObservationToken, ResolvedActorAction,
};

const OBSERVATION_TTL: Duration = Duration::from_secs(15);

pub(super) struct DesktopRequest {
    pub actor: ActorBinding,
    pub lease_deadline: Instant,
    pub operation: DesktopAction,
    pub consent: Option<DesktopConsent>,
    pub reply: MutationReply<DesktopReport>,
}

pub(super) struct DesktopConsent {
    pub epoch: u64,
    pub resume_from: Option<u64>,
}

#[derive(Default)]
pub(super) struct DesktopRuntime {
    observation: Option<Evidence>,
    indicator: bool,
    consent_epoch: u64,
    escape_down: bool,
}

impl DesktopRuntime {
    // Only the frame thread may issue or redeem a confirmation. A round trip
    // through a parked IPC handler must never outlive intervening user input.
    pub(super) fn advance_consent_epoch(&mut self) -> u64 {
        self.consent_epoch = self.consent_epoch.wrapping_add(1);
        self.consent_epoch
    }

    fn redeem(&mut self, consent: Option<DesktopConsent>) -> Result<Option<u64>, String> {
        let consent = consent
            .filter(|c| c.epoch == self.consent_epoch)
            .ok_or("desktop confirmation expired")?;
        self.advance_consent_epoch();
        Ok(consent.resume_from)
    }

    /// Esc belongs to the control indicator until its matching release.
    /// Other physical input and subsequent Escape presses belong to the user.
    pub(super) fn consume_takeover_escape(&mut self, events: &mut Vec<InputEvent>) -> bool {
        let mut end = false;
        events.retain(|event| {
            let InputEvent::Key { code: 1, state } = event else {
                return true;
            };
            if self.escape_down {
                self.escape_down = state.is_pressed();
                return false;
            }
            if !end && state.is_pressed() {
                end = true;
                if self.indicator {
                    self.escape_down = true;
                    return false;
                }
            }
            true
        });
        end
    }
}

struct Evidence {
    generation: u64,
    token: ObservationToken,
    until: Instant,
    workspace: u64,
    outputs: u64,
    signature: tessera_wayland::Signature,
    revisions: std::collections::BTreeMap<WindowId, Vec<(u64, u64)>>,
}

impl CompositorRuntime<'_> {
    pub(super) fn protected_desktop(&self) -> bool {
        self.prompts.pending_pick.is_some()
            || self.prompts.pending_app_pick.is_some()
            || self.prompts.pending_secret_prompt.is_some()
            || self.prompts.pending_confirm_pick.is_some()
            || self.prompts.pending_capability_pick.is_some()
            || self.pending_display_revert.is_some()
            || self.shell.screenshot_active()
    }

    pub(super) fn desktop_unavailable(&self) -> bool {
        !self.host.is_active() || !self.host.outputs_powered() || self.server.session_locked()
    }

    pub(super) fn interrupt_desktop(&mut self, physical: bool, escape: bool) {
        let unavailable = self.desktop_unavailable();
        if unavailable && self.prompts.pending_confirm_pick.is_some() {
            self.abandon_pending_confirm_pick("session locked, inactive or display off");
        }
        let end = escape || unavailable;
        let pause = physical || self.protected_desktop();
        if end || pause {
            self.desktop.advance_consent_epoch();
        }
        let active = {
            let mut lease = self
                .live
                .desktop_lease
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if end || lease.owner(now).is_none() {
                lease.end();
            } else if pause {
                lease.pause();
            }
            lease.generation(now).is_some()
        };
        if !active {
            self.desktop.observation = None;
        }
        if active != self.desktop.indicator {
            self.desktop.indicator = active;
            self.shell.set_desktop_control(active);
            self.mark_compositor_chrome_dirty();
        }
    }

    pub(super) fn drain_desktop_requests(&mut self, physical: bool) -> bool {
        let mut changed = false;
        for index in 0.. {
            let Some(request) = self.ingress.desktop_rx.take(index) else {
                break;
            };
            if !request.reply.admit() {
                request.reply.send(Err("desktop request expired".into()));
                continue;
            }
            let result = self.desktop_operation(
                request.actor,
                request.lease_deadline,
                request.operation,
                request.consent,
                physical,
            );
            changed |= result.as_ref().is_ok_and(|r| r.actions_dispatched > 0);
            request.reply.send(result);
        }
        self.interrupt_desktop(false, false);
        changed
    }

    fn desktop_operation(
        &mut self,
        actor: ActorBinding,
        deadline: Instant,
        operation: DesktopAction,
        consent: Option<DesktopConsent>,
        physical: bool,
    ) -> Result<DesktopReport, String> {
        self.live.revalidate_actor_session(&actor)?;
        if !self.live.desktop_authorized(&actor) {
            return Err("desktop control ceiling revoked".into());
        }
        let now = Instant::now();
        let live = std::sync::Arc::clone(&self.live);
        let mut lease = live
            .desktop_lease
            .lock()
            .map_err(|_| "desktop unavailable")?;
        let owned = lease.owner(now) == Some(&actor);
        let approved_generation = || {
            lease
                .generation(now)
                .filter(|_| owned)
                .ok_or("desktop control requires fresh user approval")
        };
        let mut observation = None;
        let mut actions_dispatched = 0;
        match operation {
            DesktopAction::Status => {}
            DesktopAction::End if owned => {
                lease.end();
                self.desktop.observation = None;
            }
            DesktopAction::Pause if owned => {
                lease.pause();
                self.desktop.observation = None;
            }
            _ if self.desktop_unavailable() || self.protected_desktop() || physical => {
                return Err("physical input or protected UI takes priority".into());
            }
            DesktopAction::Start => {
                if let Some(previous) = self.desktop.redeem(consent)? {
                    lease.resume_confirmed(&actor, previous, now)?;
                } else {
                    lease.start_confirmed(actor.clone(), deadline, now)?;
                }
                self.desktop.observation = None;
            }
            DesktopAction::Observe => {
                let generation = approved_generation()?;
                let scene = self.server.derive_visible_windows(None);
                let token = ObservationToken::generate()?;
                let revisions = self.server.desktop_surface_revisions();
                self.desktop.observation = Some(Evidence {
                    generation,
                    token: token.clone(),
                    until: now + OBSERVATION_TTL,
                    workspace: self.server.workspace_signature(),
                    outputs: self.server.outputs_revision(),
                    signature: scene.signature,
                    revisions,
                });
                observation = Some(DesktopObservation {
                    observation_token: token,
                    ttl_ms: OBSERVATION_TTL.as_millis() as u64,
                    windows: scene.windows,
                    workspaces: self.server.workspace_snapshot(),
                    outputs: tessera_protocol::OutputInfo::project(self.server.output_infos()),
                });
            }
            DesktopAction::Act {
                target_window_id,
                observation_token,
                actions,
            } => {
                let generation = approved_generation()?;
                let evidence = self
                    .desktop
                    .observation
                    .take()
                    .ok_or("observe the desktop first")?;
                if evidence.generation != generation
                    || evidence.token != observation_token
                    || now >= evidence.until
                    || self.server.workspace_signature() != evidence.workspace
                    || self.server.outputs_revision() != evidence.outputs
                {
                    return Err("stale desktop observation".into());
                }
                let scene = self.server.derive_visible_windows(None);
                if scene.signature != evidence.signature
                    || !evidence.revisions.contains_key(&target_window_id)
                    || evidence.revisions.get(&target_window_id)
                        != self
                            .server
                            .desktop_surface_revisions()
                            .get(&target_window_id)
                {
                    return Err("desktop scene changed".into());
                }
                let target = scene
                    .windows
                    .iter()
                    .find(|w| {
                        w.id == target_window_id
                            && !w.read_only
                            && !w.minimized
                            && !w.suspended_by_modal
                            && w.transition.is_none()
                    })
                    .ok_or("target is not an actionable visible window")?;
                let local = local_actions(
                    &actions,
                    target.position,
                    target.size,
                    self.server.focused_toplevel_id() == Some(target.id),
                )?;
                let events = self
                    .server
                    .prepare_desktop_input(target.id,&local)
                    .ok_or("desktop input target occluded, unfocused, grabbed or outside a physical output")?;
                if self.shell.captures_keyboard() || events.iter().any(|event| matches!(*event,
                    InputEvent::PointerMotion{x,y,..} if self.shell.captures_pointer_at(x,y,self.input_acc.display_size))) {
                    return Err("desktop input blocked by shell chrome".into());
                }
                if lease.generation(Instant::now()).is_none() || Instant::now() >= deadline {
                    return Err("desktop control expired".into());
                }
                self.server
                    .forward_agent_input_to(
                        tessera_authority::interaction_domain::HUMAN_SEAT,
                        target.id,
                        &events,
                    )
                    .map_err(|e| e.to_string())?;
                if actions.iter().any(|a| a.pointer_position().is_some()) {
                    self.synthetic_pointer_active = true;
                    self.chrome_pointer_captured = false;
                }
                for activity in agent_activities_from_applied_input(
                    tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
                    "Desktop",
                    target.id,
                    &local,
                    &events,
                    &mut self.interaction_domains.agent_activity_sequence,
                    Some(self.server.cursor_shape()),
                ) {
                    self.shell.report_agent_activity(activity);
                }
                actions_dispatched = actions.len();
            }
            DesktopAction::Pause | DesktopAction::End => {
                return Err("no desktop session for this connection".into());
            }
        }
        let owned = lease.owner(now) == Some(&actor);
        Ok(DesktopReport {
            state: if !owned {
                DesktopState::Inactive
            } else if lease.generation(now).is_some() {
                DesktopState::Active
            } else {
                DesktopState::Paused
            },
            remaining_ms: if owned {
                lease.remaining(now).as_millis() as u64
            } else {
                0
            },
            actions_dispatched,
            observation,
        })
    }
}

/// Never carry a synthetic key or button across a physical takeover.
fn local_actions(
    actions: &[ActorInputAction],
    origin: Point,
    size: tessera_primitives::Size,
    focused: bool,
) -> Result<Vec<SyntheticInputAction>, String> {
    if !(1..=64).contains(&actions.len()) {
        return Err("expected 1..64 actions".into());
    }
    let mut held = std::collections::BTreeSet::new();
    let mut local = Vec::with_capacity(actions.len());
    for action in actions {
        use tessera_primitives::input::ButtonState;
        let pair = match action {
            ActorInputAction::CommitText { .. } => {
                return Err("commit_text requires an independent domain seat".into());
            }
            ActorInputAction::Key { .. } | ActorInputAction::KeyPress { .. } if !focused => {
                return Err("observe the focused window before typing".into());
            }
            // Linux evdev Caps Lock, Num Lock and Scroll Lock change the user's
            // keyboard state even when a batch releases every key.
            ActorInputAction::Key {
                code: 58 | 69 | 70, ..
            }
            | ActorInputAction::KeyPress { code: 58 | 69 | 70 } => {
                return Err("desktop lock keys are reserved".into());
            }
            ActorInputAction::Key { code, state } => Some(((true, *code), state)),
            ActorInputAction::PointerButton {
                button,
                state,
                position: Some(_),
            } => Some(((false, *button), state)),
            ActorInputAction::PointerButton { position: None, .. } => {
                return Err("desktop buttons require a position".into());
            }
            ActorInputAction::KeyPress { code } if held.contains(&(true, *code)) => {
                return Err("key already held".into());
            }
            ActorInputAction::Click { button, .. } if held.contains(&(false, *button)) => {
                return Err("button already held".into());
            }
            _ => None,
        };
        if let Some((key, state)) = pair {
            let valid = match state {
                ButtonState::Pressed => held.insert(key),
                ButtonState::Released => held.remove(&key),
            };
            if !valid {
                return Err("unbalanced desktop input".into());
            }
        }
        let point = if let Some(p) = action.pointer_position() {
            let x = p.x.checked_sub(origin.x).ok_or("invalid x")?;
            let y = p.y.checked_sub(origin.y).ok_or("invalid y")?;
            if x < 0 || y < 0 || x >= size.w || y >= size.h {
                return Err("point is outside the target".into());
            }
            Some(Point { x, y })
        } else {
            None
        };
        let ResolvedActorAction::Synthetic(synthetic) = action.resolve(point) else {
            return Err("invalid desktop action".into());
        };
        local.push(synthetic);
    }
    if !held.is_empty() {
        return Err("release all keys and buttons within the batch".into());
    }
    Ok(local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_primitives::{Size, input::ButtonState};
    fn check(
        actions: &[ActorInputAction],
        focused: bool,
    ) -> Result<Vec<SyntheticInputAction>, String> {
        local_actions(
            actions,
            Point { x: -500, y: 20 },
            Size { w: 400, h: 300 },
            focused,
        )
    }

    #[test]
    fn takeover_escape_consumes_exactly_one_press_and_its_release() {
        let mut desktop = DesktopRuntime {
            indicator: true,
            ..Default::default()
        };
        let edge = |state| InputEvent::Key { code: 1, state };
        let mut press = vec![edge(ButtonState::Pressed)];
        assert!(desktop.consume_takeover_escape(&mut press));
        assert!(press.is_empty());
        desktop.indicator = false;
        let mut events = vec![
            edge(ButtonState::Pressed),
            edge(ButtonState::Released),
            edge(ButtonState::Pressed),
            edge(ButtonState::Released),
        ];
        assert!(desktop.consume_takeover_escape(&mut events));
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn approval_cannot_survive_an_interrupt_or_be_replayed() {
        let mut desktop = DesktopRuntime::default();
        let consent = |epoch| {
            Some(DesktopConsent {
                epoch,
                resume_from: Some(42),
            })
        };
        let stale = desktop.advance_consent_epoch();
        desktop.advance_consent_epoch();
        assert!(desktop.redeem(consent(stale)).is_err());
        assert!(desktop.redeem(None).is_err());
        let fresh = desktop.advance_consent_epoch();
        assert_eq!(desktop.redeem(consent(fresh)), Ok(Some(42)));
        assert!(desktop.redeem(consent(fresh)).is_err());
    }

    #[test]
    fn desktop_points_are_signed_and_half_open() {
        let motion = |x, y| ActorInputAction::PointerMove {
            position: Point { x, y },
        };
        assert!(check(&[motion(-500, 20), motion(-101, 319)], false).is_ok());
        for point in [
            motion(-100, 20),
            motion(-500, 320),
            motion(i32::MAX, 20),
            motion(-500, i32::MIN),
        ] {
            assert!(check(&[point], true).is_err());
        }
    }

    #[test]
    fn desktop_batches_cannot_leave_pressed_keys_or_type_into_an_unfocused_window() {
        assert!(check(&[ActorInputAction::KeyPress { code: 58 }], true).is_err());
        let down = ActorInputAction::Key {
            code: 30,
            state: ButtonState::Pressed,
        };
        let up = ActorInputAction::Key {
            code: 30,
            state: ButtonState::Released,
        };
        assert!(check(&[down.clone(), up.clone()], true).is_ok());
        assert!(check(&[down.clone(), up.clone()], false).is_err());
        assert!(check(std::slice::from_ref(&down), true).is_err());
        assert!(check(&[up.clone(), down.clone()], true).is_err());
        assert!(check(&[down.clone(), down, up], true).is_err());
        assert!(
            check(
                &[ActorInputAction::PointerButton {
                    button: 0x110,
                    state: ButtonState::Pressed,
                    position: None
                }],
                true
            )
            .is_err()
        );
    }
}
