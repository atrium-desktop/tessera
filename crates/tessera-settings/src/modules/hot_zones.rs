//! A single draft for the entire perimeter. Dragging or picking on the
//! Overview canvas edits the local draft; only Apply writes the bindings.

use crate::kit::{self, ControlState, Group, SliderSpec, Tone, ZoneEvent};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::dock::DockPosition;
use tessera_desktop::hot_zone::{
    Corner, EdgeOffset, HotZoneBinding as Binding, HotZonePlace as Place, HotZonePolicy as Policy,
    HotZoneSettings, HotZoneTarget as Target, HotZoneTrigger as Trigger,
};
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot};
use tessera_i18n::{Localizer, Message};

pub(crate) struct HotZonesModule {
    saved: HotZoneSettings,
    draft: HotZoneSettings,
    conflict: bool,
    /// Selected index into `draft.resolve().bindings`, or `None` when an empty
    /// perimeter point (`empty_place`) is selected.
    selected: Option<usize>,
    empty_place: Option<Place>,
    hovered_binding: Option<usize>,
    hovered_place: Option<Place>,
    preview_secondary: bool,
    replay: bool,
    display: Option<(f32, f32)>,
}

impl Default for HotZonesModule {
    fn default() -> Self {
        Self {
            saved: Default::default(),
            draft: Default::default(),
            conflict: false,
            // Default selects the shared Control Center / Notifications zone.
            selected: Some(3),
            empty_place: None,
            hovered_binding: None,
            hovered_place: None,
            preview_secondary: false,
            replay: false,
            display: None,
        }
    }
}

impl HotZonesModule {
    fn ensure_selection(&mut self, policy: &Policy) {
        if let Some(idx) = self.selected
            && idx >= policy.bindings.len()
        {
            self.selected = (!policy.bindings.is_empty()).then_some(0);
        }
        if self.selected.is_none() && self.empty_place.is_none() && !policy.bindings.is_empty() {
            self.selected = Some(0);
        }
    }

    fn set_bindings(&mut self, bindings: Vec<Binding>) {
        self.draft.bindings =
            if self.saved.bindings.is_none() && bindings == self.saved.resolve().bindings {
                None
            } else {
                Some(bindings)
            };
    }

    fn handle_canvas_event(&mut self, event: ZoneEvent) {
        match event {
            ZoneEvent::Hover { binding, place } => {
                self.hovered_binding = binding;
                self.hovered_place = place;
            }
            ZoneEvent::Select(index) => {
                if self.selected != Some(index) {
                    self.selected = Some(index);
                    self.empty_place = None;
                    self.preview_secondary = false;
                }
                self.replay = true;
            }
            ZoneEvent::SelectEmpty(place) => {
                self.selected = None;
                self.empty_place = Some(place);
                self.preview_secondary = false;
            }
            ZoneEvent::Move {
                index,
                place,
                dragging,
            } => {
                let mut bindings = self.draft.resolve().bindings;
                if let Some(binding) = bindings.get_mut(index) {
                    binding.place = place;
                    self.set_bindings(bindings);
                    self.selected = Some(index);
                    self.empty_place = None;
                    if !dragging {
                        self.replay = true;
                    }
                }
            }
        }
    }

    fn describe_place(i18n: &Localizer, place: Place) -> String {
        use Message::*;
        match place {
            Place::Edge { edge, at } => {
                let edge_name = i18n.text(match edge {
                    DockPosition::Top => ZoneTop,
                    DockPosition::Bottom => ZoneBottom,
                    DockPosition::Left => ZoneLeft,
                    DockPosition::Right => ZoneRight,
                });
                format!("{edge_name} · {:.0}%", at.percent())
            }
            Place::Corner { corner } => i18n
                .text(match corner {
                    Corner::TopLeft => ZoneTopLeft,
                    Corner::TopRight => ZoneTopRight,
                    Corner::BottomLeft => ZoneBottomLeft,
                    Corner::BottomRight => ZoneBottomRight,
                })
                .to_owned(),
        }
    }

    fn caption(&self, i18n: &Localizer, policy: &Policy) -> String {
        let label = |target| {
            TARGETS
                .iter()
                .find(|(t, _)| *t == target)
                .map_or("", |(_, m)| i18n.text(*m))
        };
        if let Some(idx) = self.hovered_binding.or(self.selected)
            && let Some(binding) = policy.bindings.get(idx)
        {
            let place = Self::describe_place(i18n, binding.place);
            let trigger = if binding.trigger == Trigger::Hover {
                Message::ZoneHover
            } else {
                Message::AgentClick
            };
            let mut text = format!(
                "{place}  ·  {} · {}",
                i18n.text(trigger),
                label(binding.target)
            );
            if let Some(other) = binding.secondary {
                text.push_str(&format!(
                    "  ·  {} · {}",
                    i18n.text(Message::ZoneRightClick),
                    label(other)
                ));
            }
            return text;
        }
        if let Some(place) = self.hovered_place.or(self.empty_place) {
            return format!(
                "{}  ·  {}",
                Self::describe_place(i18n, place),
                i18n.text(Message::ZoneEmpty)
            );
        }
        i18n.text(Message::ZoneMap).to_owned()
    }

    fn actions(&mut self, group: &mut Group<'_, '_, '_>, policy: &Policy) {
        use Message::*;
        let i18n = group.kit().i18n();

        let current_place = self
            .selected
            .and_then(|i| policy.bindings.get(i).map(|b| b.place))
            .or(self.empty_place);
        let Some(place) = current_place else {
            group.note(None, i18n.text(ZoneMap));
            return;
        };

        // Fine-tune slider for edge zones (accessible & keyboard-friendly complement to dragging).
        if let Place::Edge { edge, at } = place {
            let mut pct = at.percent();
            let reading = format!("{pct:.0}%");
            if group.slider(
                &SliderSpec {
                    id: "zone-offset",
                    title: i18n.text(ZonePosition),
                    value_text: &reading,
                    range: (0.0, 100.0),
                    ends: Some((i18n.text(ZoneStart), i18n.text(ZoneEnd))),
                    state: ControlState::Enabled,
                },
                &mut pct,
            ) {
                let next_place = Place::edge(edge, EdgeOffset::from_fraction(pct / 100.0));
                if let Some(idx) = self.selected {
                    let mut bindings = policy.bindings.clone();
                    if let Some(b) = bindings.get_mut(idx) {
                        b.place = next_place;
                        self.set_bindings(bindings);
                        self.replay = true;
                    }
                } else {
                    self.empty_place = Some(next_place);
                }
            }
        }

        let dock_elsewhere = policy.bindings.iter().enumerate().any(|(i, b)| {
            Some(i) != self.selected
                && (b.target == Target::Dock || b.secondary == Some(Target::Dock))
        });
        let old = self.selected.and_then(|i| policy.bindings.get(i).copied());
        let mut primary = old.map(|b| b.target);
        let mut secondary = old.and_then(|b| b.secondary);
        let mut trigger = old.map(|b| b.trigger).unwrap_or(Trigger::Click);
        let dock_allowed = place.is_edge() && !dock_elsewhere;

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
            self.preview_secondary = false;
            self.replay = true;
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
                self.replay = true;
            }
            if trigger == Trigger::Click {
                if choose_target(
                    group,
                    "zone-secondary",
                    ZoneRightClick,
                    &mut secondary,
                    Some(target),
                    dock_allowed,
                ) {
                    if secondary.is_none() {
                        self.preview_secondary = false;
                    }
                    self.replay = true;
                }
                if secondary.is_some() {
                    let mut preview_idx = usize::from(self.preview_secondary);
                    if group.segmented(
                        "zone-preview-button",
                        i18n.text(ZonePreviewTrigger),
                        None,
                        &mut preview_idx,
                        &[i18n.text(AgentClick), i18n.text(ZoneRightClick)],
                    ) {
                        self.preview_secondary = preview_idx == 1;
                        self.replay = true;
                    }
                }
            } else {
                secondary = None;
                self.preview_secondary = false;
            }
        } else {
            group.note(None, i18n.text(ZoneInert));
        }

        let next = primary.map(|target| Binding {
            place,
            target,
            trigger,
            secondary,
        });
        if old != next {
            let mut bindings = policy.bindings.clone();
            match (self.selected, next) {
                (Some(idx), Some(binding)) => {
                    bindings[idx] = binding;
                    self.set_bindings(bindings);
                }
                (Some(idx), None) => {
                    let removed_place = bindings[idx].place;
                    bindings.remove(idx);
                    self.set_bindings(bindings);
                    self.selected = None;
                    self.empty_place = Some(removed_place);
                    self.preview_secondary = false;
                }
                (None, Some(binding)) => {
                    let idx = bindings.len();
                    bindings.push(binding);
                    self.set_bindings(bindings);
                    self.selected = Some(idx);
                    self.empty_place = None;
                    self.replay = true;
                }
                (None, None) => {}
            }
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
        if let Some(event) = kit.zone_event {
            self.handle_canvas_event(event);
        }
        let policy = self.draft.resolve();
        self.ensure_selection(&policy);
        let display = self.display.unwrap_or((1920., 1080.));

        let node = kit.group(frame, "zone-overview", None, None, |group| {
            let height = (group.inner_width() * display.1 / display.0.max(1.)).clamp(176., 264.);
            let (node, _clicked) = group.canvas(Message::ZoneMap, height);
            let caption = self.caption(i18n, &policy);
            group.note(None, &caption);
            node
        });

        kit.group(frame, "zone-actions", None, None, |group| {
            self.actions(group, &policy)
        });

        let policy_after = self.draft.resolve();
        let label = i18n.text(Message::ZoneRestore);
        let width = kit.measure(frame, label, kit.body_size()) + kit.scaled(40.);
        kit.group(frame, "zone-defaults", None, None, |group| {
            if policy_after.dock_edge().is_none() {
                group.note(Some(Tone::Warning), i18n.text(Message::ZoneNoDock));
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
                self.selected = Some(3);
                self.empty_place = None;
                self.preview_secondary = false;
                self.replay = true;
            }
        });

        let replay = std::mem::take(&mut self.replay);
        kit.panel.set(Some((
            node,
            kit::Panel::Zones {
                display,
                selected: self.selected,
                empty_place: self.empty_place,
                policy: self.draft.resolve(),
                preview_secondary: self.preview_secondary,
                replay,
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
        self.replay = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_a_zone_updates_its_continuous_place_and_marks_draft_dirty() {
        let mut editor = HotZonesModule::default();
        let moved = Place::edge(DockPosition::Left, EdgeOffset::clamped(320));
        editor.handle_canvas_event(ZoneEvent::Move {
            index: 3,
            place: moved,
            dragging: false,
        });
        assert_eq!(editor.draft_state(), DraftState::Dirty);
        assert_eq!(editor.draft.resolve().bindings[3].place, moved);
        assert!(editor.replay);
    }

    #[test]
    fn a_changed_mapping_cannot_silently_overwrite_an_external_edit() {
        let mut editor = HotZonesModule::default();
        editor.handle_canvas_event(ZoneEvent::Move {
            index: 3,
            place: Place::edge(DockPosition::Top, EdgeOffset::clamped(820)),
            dragging: false,
        });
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
