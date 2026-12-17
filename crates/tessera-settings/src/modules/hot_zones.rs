//! A single draft for the entire perimeter. Changing the selected slot is
//! local navigation. Only Apply writes the current set of bindings.

use crate::kit::{self, Group, Tone};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::hot_zone::{
    EdgePosition as Position, HotZoneBinding as Binding, HotZonePolicy as Policy, HotZoneSettings,
    HotZoneSlot as Slot, HotZoneTarget as Target, HotZoneTrigger as Trigger,
};
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot};
use tessera_i18n::Message;

pub(crate) struct HotZonesModule {
    saved: HotZoneSettings,
    draft: HotZoneSettings,
    conflict: bool,
    slot: Slot,
    position: Position,
    display: Option<(f32, f32)>,
}

impl Default for HotZonesModule {
    fn default() -> Self {
        Self {
            saved: Default::default(),
            draft: Default::default(),
            conflict: false,
            slot: Slot::Top,
            position: Position::After,
            display: None,
        }
    }
}

impl HotZonesModule {
    fn on_slot(&self, b: &Binding) -> bool {
        b.slot == self.slot && b.position == self.position
    }

    fn positions(&self, policy: &Policy) -> Vec<Position> {
        Position::ALL
            .into_iter()
            .filter(|&p| self.fits(p) || policy.binding_for(self.slot, p).is_some())
            .collect()
    }

    fn fits(&self, position: Position) -> bool {
        self.display.is_none_or(|(w, h)| {
            let length = if matches!(self.slot, Slot::Top | Slot::Bottom) {
                w
            } else {
                h
            };
            position.fraction(length).is_some()
        })
    }

    // Retain declaration order because the first primary action owns placement.
    fn replace(&mut self, next: Option<Binding>) {
        let mut bindings = self.draft.resolve().bindings;
        let index = bindings.iter().position(|b| self.on_slot(b));
        match (index, next) {
            (Some(i), Some(b)) => bindings[i] = b,
            (Some(i), None) => {
                bindings.remove(i);
            }
            (None, Some(b)) => bindings.push(b),
            (None, None) => return,
        }
        self.draft.bindings =
            if self.saved.bindings.is_none() && bindings == self.saved.resolve().bindings {
                None
            } else {
                Some(bindings)
            };
    }

    fn location(&mut self, group: &mut Group<'_, '_, '_>, policy: &Policy) {
        use Message::*;
        let i18n = group.kit().i18n();
        let mut slot = Slot::ALL
            .iter()
            .position(|&s| s == self.slot)
            .unwrap_or_default();
        let labels = [
            ZoneTop,
            ZoneBottom,
            ZoneLeft,
            ZoneRight,
            ZoneTopLeft,
            ZoneTopRight,
            ZoneBottomLeft,
            ZoneBottomRight,
        ]
        .map(|m| i18n.text(m));
        if group.choice(
            "zone-edge",
            i18n.text(ZoneLocation),
            None,
            &mut slot,
            &labels,
            true,
        ) {
            self.slot = Slot::ALL[slot];
            self.position = Position::Center;
        }
        if self.slot.is_corner() {
            return;
        }
        let positions = self.positions(policy);
        let mut index = positions
            .iter()
            .position(|&p| p == self.position)
            .unwrap_or_else(|| {
                positions
                    .iter()
                    .position(|p| *p == Position::Center)
                    .unwrap_or_default()
            });
        let hint = if matches!(self.slot, Slot::Top | Slot::Bottom) {
            ZoneHorizontal
        } else {
            ZoneVertical
        };
        let labels: Vec<_> = positions
            .iter()
            .map(|p| {
                i18n.text(match p {
                    Position::Start => ZoneStart,
                    Position::NearStart => ZoneNearStart,
                    Position::Before => ZoneBefore,
                    Position::Center => ZoneCenter,
                    Position::After => ZoneAfter,
                    Position::NearEnd => ZoneNearEnd,
                    Position::End => ZoneEnd,
                })
            })
            .collect();
        group.choice(
            "zone-position",
            i18n.text(ZonePosition),
            Some(i18n.text(hint)),
            &mut index,
            &labels,
            true,
        );
        self.position = positions[index];
        if !self.fits(self.position) {
            group.note(Some(Tone::Info), i18n.text(ZoneDormant));
        }
    }

    fn actions(&mut self, group: &mut Group<'_, '_, '_>, policy: &Policy) {
        use Message::*;
        let i18n = group.kit().i18n();
        let dock_elsewhere = policy.bindings.iter().any(|b| {
            !self.on_slot(b) && (b.target == Target::Dock || b.secondary == Some(Target::Dock))
        });
        let old = policy.binding_for(self.slot, self.position);
        let mut primary = old.map(|b| b.target);
        let mut secondary = old.and_then(|b| b.secondary);
        let mut trigger = old.map(|b| b.trigger).unwrap_or(Trigger::Click);
        let dock_allowed = self.slot.is_edge() && !dock_elsewhere;
        if choose_target(
            group,
            "zone-primary",
            ZoneAction,
            &mut primary,
            None,
            dock_allowed,
        ) {
            if primary == secondary {
                secondary = None;
            }
            if let Some(target) = primary
                && secondary.is_none()
            {
                trigger = target.capability().default_trigger;
            }
        }
        if let Some(target) = primary {
            let mut mode = usize::from(trigger == Trigger::Hover);
            if group.segmented(
                "zone-trigger",
                i18n.text(ZoneTrigger),
                None,
                &mut mode,
                &[i18n.text(AgentClick), i18n.text(ZoneHover)],
            ) {
                trigger = if mode == 0 {
                    Trigger::Click
                } else {
                    Trigger::Hover
                };
            }
            if trigger == Trigger::Click {
                choose_target(
                    group,
                    "zone-secondary",
                    ZoneRightClick,
                    &mut secondary,
                    Some(target),
                    dock_allowed,
                );
            } else {
                secondary = None;
            }
        } else {
            group.note(None, i18n.text(ZoneInert));
        }
        let next = primary.map(|target| Binding {
            slot: self.slot,
            position: self.position,
            target,
            trigger,
            secondary,
        });
        if old != next {
            self.replace(next);
        }
    }
}

const TARGETS: [(Target, Message); 7] = [
    (Target::ControlCenter, Message::ControlCenter),
    (Target::Notifications, Message::Notifications),
    (Target::GlanceHud, Message::ZoneGlance),
    (Target::Overview, Message::ZoneOverview),
    (Target::ShowDesktop, Message::ZoneShowDesktop),
    (Target::Pivot, Message::Applications),
    (Target::Dock, Message::Dock),
];

fn choose_target(
    group: &mut Group<'_, '_, '_>,
    id: &str,
    title: Message,
    selected: &mut Option<Target>,
    exclude: Option<Target>,
    dock_allowed: bool,
) -> bool {
    use Message::*;
    let i18n = group.kit().i18n();
    let mut options = vec![None];
    let mut labels = vec![i18n.text(ZoneEmpty)];
    for (target, label) in TARGETS {
        if exclude == Some(target) || (target == Target::Dock && !dock_allowed) {
            continue;
        }
        options.push(Some(target));
        labels.push(i18n.text(label));
    }
    let mut index = options
        .iter()
        .position(|opt| opt == selected)
        .unwrap_or_default();
    if group.choice(id, i18n.text(title), None, &mut index, &labels, true) {
        *selected = options[index];
        true
    } else {
        false
    }
}

impl SettingsModule for HotZonesModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("hot-zones"),
            title: Message::HotZones,
            summary: Message::HotZonesDescription,
            icon: Glyph::MousePointer.id(),
            tint: PageTint::Teal,
            category: ModuleCategory::Personalization,
            keywords: &[
                "hot zones",
                "edge",
                "corner",
                "pointer",
                "hover",
                "control center",
                "notifications",
            ],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        let policy = self.draft.resolve();
        let display = self.display.unwrap_or((1920., 1080.));
        let node = kit.group(frame, "zone-location", None, None, |group| {
            let height = (group.inner_width() * display.1 / display.0.max(1.)).clamp(154., 244.);
            let (node, clicked) = group.canvas(Message::ZoneMap, height);
            if clicked && let Some((slot, position)) = kit.zone_pick {
                self.slot = slot;
                self.position = position;
            }
            // The caption identifies the mounted components before a click.
            if let Some((slot, position)) = kit.zone_pick {
                let label = |target| {
                    TARGETS
                        .iter()
                        .find(|(t, _)| *t == target)
                        .map_or("", |(_, m)| i18n.text(*m))
                };
                if let Some(binding) = policy.binding_for(slot, position) {
                    let trigger = if binding.trigger == Trigger::Hover {
                        Message::ZoneHover
                    } else {
                        Message::AgentClick
                    };
                    let mut text = format!("{} · {}", i18n.text(trigger), label(binding.target));
                    if let Some(other) = binding.secondary {
                        text.push_str(&format!(
                            "     {} · {}",
                            i18n.text(Message::ZoneRightClick),
                            label(other)
                        ));
                    }
                    group.note(None, &text);
                } else {
                    group.note(None, i18n.text(Message::ZoneEmpty));
                }
            } else {
                group.note(None, i18n.text(Message::ZoneMap));
            }
            self.location(group, &policy);
            node
        });
        kit.group(frame, "zone-actions", None, None, |group| {
            self.actions(group, &policy)
        });
        let label = i18n.text(Message::ZoneRestore);
        let width = kit.measure(frame, label, kit.body_size()) + kit.scaled(40.);
        kit.group(frame, "zone-defaults", None, None, |group| {
            if policy.dock_slot().is_none() {
                group.note(Some(Tone::Warning), i18n.text(Message::ZoneNoDock));
            } else if self.slot.is_edge() {
                group.note(None, i18n.text(Message::ZoneDockHint));
            }
            let enabled = self.draft.bindings.is_some();
            if group.row(
                i18n.text(Message::ZoneRestoreHint),
                None,
                enabled,
                width,
                |f, kit| kit::button(f, kit, label, false, !enabled),
            ) {
                self.draft.bindings = None;
            }
        });
        kit.panel.set(Some((
            node,
            kit::Panel::Zones {
                display,
                selected: (self.slot, self.position),
                policy: self.draft.resolve(),
            },
        )));
    }

    fn draft_state(&self) -> DraftState {
        if self.conflict {
            DraftState::Invalid(Message::ZoneConflict)
        } else if self.draft == self.saved {
            DraftState::Clean
        } else if self.draft.resolve().validate().is_err() {
            DraftState::Invalid(Message::ZoneInvalid)
        } else {
            DraftState::Dirty
        }
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        // The shell and pointer input are both sized to the primary output.
        self.display = snapshot.display.outputs.first().map(|o| {
            let size = o.geometry.logical_size();
            (size.w as f32, size.h as f32)
        });
        let next = &snapshot.hot_zones;
        if self.draft == self.saved || self.draft == *next {
            self.draft = next.clone();
            self.conflict = false;
        } else if next.bindings != self.saved.bindings {
            self.conflict = true;
        }
        self.saved = next.clone();
        self.draft.dock_position = next.dock_position;
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() == DraftState::Dirty {
            out.actions.push(SettingsAction::SetHotZones {
                bindings: self.draft.bindings.clone(),
            });
            self.saved = self.draft.clone();
        }
    }

    fn revert(&mut self) {
        self.draft = self.saved.clone();
        self.conflict = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_follow_logical_edge_length_and_keep_dormant_assignments_editable() {
        let mut editor = HotZonesModule {
            display: Some((1920., 740.)),
            ..Default::default()
        };
        let mut policy = editor.draft.resolve();
        assert_eq!(editor.positions(&policy), Position::ALL);
        editor.slot = Slot::Left;
        assert_eq!(editor.positions(&policy), [Position::Center]);
        policy.bindings.push(Binding {
            position: Position::Before,
            ..Binding::new(Slot::Left, Target::Notifications)
        });
        assert_eq!(
            editor.positions(&policy),
            [Position::Before, Position::Center]
        );
        assert!(!editor.fits(Position::Before));
        editor.display = Some((980., 1260.));
        assert_eq!(editor.positions(&policy).len(), 5);
        editor.slot = Slot::Top;
        // 980px fits Start, Center, End, plus the dormant default After binding.
        assert_eq!(editor.positions(&policy).len(), 4);
    }

    #[test]
    fn a_changed_mapping_cannot_silently_overwrite_an_external_edit() {
        let mut editor = HotZonesModule::default();
        editor.replace(None);
        assert_eq!(editor.draft_state(), DraftState::Dirty);
        let mut next = SettingsSnapshot {
            revision: 2,
            ..Default::default()
        };
        editor.update_settings(&next);
        assert_eq!(editor.draft_state(), DraftState::Dirty);
        next.hot_zones.bindings = Some(vec![]);
        editor.update_settings(&next);
        assert_eq!(
            editor.draft_state(),
            DraftState::Invalid(Message::ZoneConflict)
        );
        let mut out = ModuleEvents::default();
        editor.apply(&mut out);
        assert!(out.actions.is_empty());
        editor.revert();
        assert_eq!(editor.draft_state(), DraftState::Clean);
        assert_eq!(editor.draft.bindings, Some(vec![]));
        editor.draft.bindings = None;
        editor.apply(&mut out);
        assert_eq!(
            out.actions,
            [SettingsAction::SetHotZones { bindings: None }]
        );
    }
}
