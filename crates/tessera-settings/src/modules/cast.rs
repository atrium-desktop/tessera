//! The service supplies compatible modes after M3. Store a timing, never
//! the peer's wire descriptor or a menu index that can change on reconnect.
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::cast::{CastPreferences, Priority, ReceiverModes};
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot};
use tessera_i18n::Message;

#[derive(Default)]
pub(crate) struct CastModule {
    saved: CastPreferences,
    draft: CastPreferences,
    devices: Vec<ReceiverModes>,
    selected: Option<String>,
}

impl SettingsModule for CastModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("cast"),
            title: Message::CastPreferences,
            summary: Message::CastPreferencesDescription,
            icon: Glyph::Cast.id(),
            tint: PageTint::Blue,
            category: ModuleCategory::Hardware,
            keywords: &[
                "miracast",
                "projector",
                "wireless",
                "bitrate",
                "refresh",
                "投影",
                "码率",
            ],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, f: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i = kit.i18n();
        let mut ids: Vec<_> = self.devices.iter().map(|r| r.id.as_str()).collect();
        for key in self.draft.devices.keys() {
            if !ids.contains(&key.as_str()) {
                ids.push(key);
            }
        }
        let mut labels = vec![i.text(Message::CastDefaults)];
        labels.extend(ids.iter().map(|&id| {
            self.devices
                .iter()
                .find(|r| r.id == id)
                .map_or(id, |r| r.name.as_str())
        }));
        let mut target = ids
            .iter()
            .position(|id| Some(*id) == self.selected.as_deref())
            .map_or(0, |n| n + 1);
        kit.group(
            f,
            "cast-target",
            None,
            Some(i.text(Message::CastDeviceHint)),
            |g| {
                g.choice(
                    "cast-receiver",
                    i.text(Message::CastReceiver),
                    None,
                    &mut target,
                    &labels,
                    labels.len() > 1,
                );
            },
        );
        self.selected = target
            .checked_sub(1)
            .and_then(|n| ids.get(n))
            .map(|id| id.to_string());
        let device = self
            .selected
            .as_ref()
            .and_then(|id| self.devices.iter().find(|r| &r.id == id));
        let mut editable = true;
        if let Some(id) = &self.selected {
            editable = self.draft.devices.contains_key(id);
            kit.group(f, "cast-device", None, None, |g| {
                if let Some(r) = device {
                    g.value(
                        i.text(Message::CastPrevious),
                        None,
                        &format!("{} · {} Mbit/s", r.selected, r.peak_mbps),
                    );
                }
                if g.switch(
                    "cast-override",
                    i.text(Message::CastOverride),
                    None,
                    &mut editable,
                    true,
                ) {
                    if editable {
                        self.draft.devices.insert(id.clone(), self.draft.default);
                    } else {
                        self.draft.devices.remove(id);
                    }
                }
            });
        }
        let policy = match &self.selected {
            Some(id) if editable => self.draft.devices.entry(id.clone()).or_default(),
            _ => &mut self.draft.default,
        };
        kit.group(
            f,
            "cast-video",
            None,
            Some(i.text(Message::CastPeakHint)),
            |g| {
                let priorities = [
                    Priority::Auto,
                    Priority::Quality,
                    Priority::Motion,
                    Priority::LowLatency,
                ];
                let mut n = priorities
                    .iter()
                    .position(|p| *p == policy.priority)
                    .unwrap_or_default();
                let choices = [
                    Message::Automatic,
                    Message::CastQuality,
                    Message::CastMotion,
                    Message::CastLatency,
                ]
                .map(|key| i.text(key));
                if g.choice(
                    "cast-priority",
                    i.text(Message::CastPriority),
                    None,
                    &mut n,
                    &choices,
                    editable,
                ) {
                    policy.priority = priorities[n];
                    policy.timing = None;
                }
                if device.is_some() || policy.timing.is_some() {
                    let mut timings = device.map(|d| d.timings.clone()).unwrap_or_default();
                    if let Some(t) = policy.timing
                        && !timings.contains(&t)
                    {
                        timings.push(t);
                    }
                    let mut n = timings
                        .iter()
                        .position(|t| Some(*t) == policy.timing)
                        .map_or(0, |n| n + 1);
                    let strings: Vec<_> = timings
                        .iter()
                        .map(|t| {
                            if device.is_some_and(|d| !d.timings.contains(t)) {
                                format!("{t} · {}", i.text(Message::Unavailable))
                            } else {
                                t.to_string()
                            }
                        })
                        .collect();
                    let labels: Vec<_> = std::iter::once(i.text(Message::Automatic))
                        .chain(strings.iter().map(String::as_str))
                        .collect();
                    if g.choice(
                        "cast-timing",
                        i.text(Message::ResolutionAndRefresh),
                        Some(i.text(Message::CastModeHint)),
                        &mut n,
                        &labels,
                        editable,
                    ) {
                        policy.timing = n.checked_sub(1).and_then(|n| timings.get(n)).copied();
                    }
                }
                let mut n = usize::from(policy.peak_mbps.unwrap_or_default());
                let rates: Vec<_> = (1..=20).map(|v| format!("{v} Mbit/s")).collect();
                let labels: Vec<_> = std::iter::once(i.text(Message::Automatic))
                    .chain(rates.iter().map(String::as_str))
                    .collect();
                if g.choice(
                    "cast-peak",
                    i.text(Message::CastPeak),
                    None,
                    &mut n,
                    &labels,
                    editable,
                ) {
                    policy.peak_mbps = (n != 0).then_some(n as u8);
                }
            },
        );
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        if self.draft == self.saved {
            self.draft = snapshot.cast.clone();
        }
        self.saved = snapshot.cast.clone();
        self.devices = snapshot.receivers.clone();
    }
    fn draft_state(&self) -> DraftState {
        if self.saved == self.draft {
            DraftState::Clean
        } else if self.draft.validate().is_err() {
            DraftState::Invalid(Message::CastInvalid)
        } else {
            DraftState::Dirty
        }
    }
    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() == DraftState::Dirty {
            out.actions.push(SettingsAction::SetCastVideo {
                preferences: self.draft.clone(),
            });
            self.saved = self.draft.clone();
        }
    }
    fn revert(&mut self) {
        self.draft = self.saved.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receiver_refresh_preserves_pending_edit_and_revert_uses_current_snapshot() {
        let mut page = CastModule::default();
        page.draft.default.priority = Priority::Motion;
        let mut snapshot = SettingsSnapshot::default();
        snapshot.cast.default.priority = Priority::Quality;
        page.update_settings(&snapshot);
        assert_eq!(page.draft.default.priority, Priority::Motion);
        page.revert();
        assert_eq!(page.draft.default.priority, Priority::Quality);
        page.draft.default.peak_mbps = Some(6);
        let mut out = ModuleEvents::default();
        page.apply(&mut out);
        assert!(
            matches!(out.actions.as_slice(),[SettingsAction::SetCastVideo{preferences}] if preferences.default.peak_mbps==Some(6))
        );
    }
}
