use optics_ui::{Align, Frame, LayoutOpts};
use tessera_design::icons::Glyph;
use tessera_desktop::settings::IdleSettings;
use tessera_desktop::settings::SettingsAction;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::{Localizer, Message};

use crate::kit::{self, ControlState, Group, Name, SliderSpec};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleAvailability, ModuleCategory, ModuleEvents, ModuleId,
    ModuleMetadata, PageTint, SettingsModule,
};

/// Width of a stage's timeout menu at 1× text scale.
const TIMEOUT_W: f32 = 168.0;

pub(crate) const POWER_MODULE_ID: ModuleId = ModuleId::new("power");

/// A transactional editor for the security-ordered inactivity policy.
///
/// `touched` records that the user edited the draft since it was last reset,
/// which decides whether a newer snapshot may replace it. Whether there is
/// anything to apply is a diff: editing a value and editing it back leaves
/// nothing pending.
pub(crate) struct PowerModule {
    authoritative: IdleSettings,
    draft: IdleSettings,
    touched: bool,
}

impl PowerModule {
    pub(crate) fn new() -> Self {
        let settings = IdleSettings::default();
        Self {
            authoritative: settings,
            draft: settings,
            touched: false,
        }
    }

    fn reset_editor(&mut self) {
        self.draft = self.authoritative;
        self.touched = false;
    }

    /// Whether the draft differs from the authoritative policy.
    fn edited(&self) -> bool {
        self.touched && self.draft != self.authoritative
    }

    /// Preserve the security order when a timeout changes. The selected stage
    /// wins and later enabled stages move forward by at least one minute.
    fn normalize_after(&mut self, selected: usize) {
        let mut stages = [
            self.draft.dim_after_seconds,
            self.draft.lock_after_seconds,
            self.draft.display_off_after_seconds,
            self.draft.suspend_after_seconds,
        ];
        if selected != 0 && stages[selected] != 0 {
            let previous = stages[..selected]
                .iter()
                .rev()
                .copied()
                .find(|seconds| *seconds != 0)
                .unwrap_or(0);
            if stages[selected] <= previous {
                stages[selected] = previous
                    .saturating_add(60)
                    .min(IdleSettings::MAX_TIMEOUT_SECONDS);
            }
        }
        let mut previous = stages[selected];
        for stage in stages.iter_mut().skip(selected + 1) {
            if *stage != 0 && *stage <= previous {
                *stage = previous
                    .checked_add(60)
                    .filter(|seconds| *seconds <= IdleSettings::MAX_TIMEOUT_SECONDS)
                    .unwrap_or(0);
            }
            if *stage != 0 {
                previous = *stage;
            }
        }
        [
            self.draft.dim_after_seconds,
            self.draft.lock_after_seconds,
            self.draft.display_off_after_seconds,
            self.draft.suspend_after_seconds,
        ] = stages;
    }

    fn toggle_stage(&mut self, stage: usize, enabled: bool) {
        let defaults = IdleSettings::default();
        let mut stages = [
            self.draft.dim_after_seconds,
            self.draft.lock_after_seconds,
            self.draft.display_off_after_seconds,
            self.draft.suspend_after_seconds,
        ];
        if enabled {
            let fallback = [
                defaults.dim_after_seconds,
                defaults.lock_after_seconds,
                defaults.display_off_after_seconds,
                defaults.suspend_after_seconds,
            ][stage];
            let previous = stages[..stage]
                .iter()
                .rev()
                .copied()
                .find(|seconds| *seconds != 0)
                .unwrap_or(0);
            stages[stage] = fallback.max(previous.saturating_add(60));
        } else {
            stages[stage] = 0;
            // Power transitions without a lock boundary are never exposed as
            // a transient draft.
            if stage == 1 {
                stages[2] = 0;
                stages[3] = 0;
            }
        }
        [
            self.draft.dim_after_seconds,
            self.draft.lock_after_seconds,
            self.draft.display_off_after_seconds,
            self.draft.suspend_after_seconds,
        ] = stages;
        self.normalize_after(stage);
    }

    fn stage_editable(&self, stage: usize) -> bool {
        if !self.draft.enabled || (stage >= 2 && self.draft.lock_after_seconds == 0) {
            return false;
        }
        [
            self.draft.dim_after_seconds,
            self.draft.lock_after_seconds,
            self.draft.display_off_after_seconds,
            self.draft.suspend_after_seconds,
        ][..stage]
            .iter()
            .copied()
            .filter(|seconds| *seconds != 0)
            .max()
            .unwrap_or(0)
            < IdleSettings::MAX_TIMEOUT_SECONDS
    }
}

impl Default for PowerModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for PowerModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: POWER_MODULE_ID,
            title: Message::PowerManagement,
            summary: Message::PowerManagementDescription,
            icon: Glyph::BatteryCharging.id(),
            tint: PageTint::Green,
            category: ModuleCategory::System,
            keywords: &[
                "power", "idle", "lock", "screen", "display", "sleep", "suspend",
            ],
            apply_policy: ApplyPolicy::Explicit,
            availability: ModuleAvailability::Available,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();

        kit.group(frame, "power-automatic", None, None, |group| {
            if group.switch(
                "power-automatic-idle",
                i18n.text(Message::AutomaticIdle),
                Some(i18n.text(Message::AutomaticIdleDescription)),
                &mut self.draft.enabled,
                true,
            ) {
                self.touched = true;
            }
        });

        kit.group(
            frame,
            "power-stages",
            Some(i18n.text(Message::PowerIdleStages)),
            Some(i18n.text(Message::PowerApplyHint)),
            |group| {
                self.stage_row(
                    group,
                    0,
                    "power-dim",
                    Message::DimDisplay,
                    Message::DimDisplayDescription,
                );
                if self.draft.dim_after_seconds != 0 {
                    let mut percent = f32::from(self.draft.dim_percent);
                    let reading = format!("{}%", self.draft.dim_percent);
                    // Present but blocked while automatic idle is off: the
                    // level is kept, not unavailable.
                    if group.slider(
                        &SliderSpec {
                            id: "power-dim-level",
                            title: i18n.text(Message::DimLevel),
                            value_text: &reading,
                            range: (1.0, 100.0),
                            ends: None,
                            state: ControlState::enabled_if(self.draft.enabled),
                        },
                        &mut percent,
                    ) {
                        self.draft.dim_percent = percent.round().clamp(1.0, 100.0) as u8;
                        self.touched = true;
                    }
                }
                self.stage_row(
                    group,
                    1,
                    "power-lock",
                    Message::LockAfterIdle,
                    Message::LockAfterIdleDescription,
                );
                self.stage_row(
                    group,
                    2,
                    "power-display-off",
                    Message::TurnDisplayOff,
                    Message::TurnDisplayOffDescription,
                );
                self.stage_row(
                    group,
                    3,
                    "power-suspend",
                    Message::SuspendAutomatically,
                    Message::SuspendAutomaticallyDescription,
                );
            },
        );
    }

    fn draft_state(&self) -> DraftState {
        if !self.edited() {
            DraftState::Clean
        } else if self.draft.validate().is_err() {
            DraftState::Invalid(Message::InvalidPowerSettings)
        } else {
            DraftState::Dirty
        }
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() == DraftState::Dirty {
            out.actions.push(SettingsAction::SetIdle {
                settings: self.draft,
            });
            // The draft is now what the compositor holds; the confirming
            // snapshot (or a rejection's fresh one) replaces it.
            self.authoritative = self.draft;
            self.touched = false;
        }
    }

    fn revert(&mut self) {
        self.reset_editor();
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        // Decide against the policy the draft was edited from: an untouched
        // draft, or one edited back to where it started, follows the new
        // snapshot; a pending edit survives it.
        let pending = self.edited();
        self.authoritative = snapshot.idle;
        if !pending {
            self.reset_editor();
        }
    }
}

impl PowerModule {
    fn stage_seconds(&mut self, stage: usize) -> &mut u32 {
        match stage {
            0 => &mut self.draft.dim_after_seconds,
            1 => &mut self.draft.lock_after_seconds,
            2 => &mut self.draft.display_off_after_seconds,
            _ => &mut self.draft.suspend_after_seconds,
        }
    }

    /// One idle stage: its title and description, the timeout menu while the
    /// stage is on, and the switch that turns it on or off.
    fn stage_row(
        &mut self,
        group: &mut Group<'_, '_, '_>,
        stage: usize,
        id: &str,
        title: Message,
        description: Message,
    ) {
        let i18n = group.kit().i18n();
        let editable = self.stage_editable(stage);
        let seconds = *self.stage_seconds(stage);
        let mut enabled = seconds != 0;
        let presets = timeout_presets(seconds);
        let labels = presets
            .iter()
            .map(|preset| format_duration(*preset, i18n))
            .collect::<Vec<_>>();
        let items = labels.iter().map(String::as_str).collect::<Vec<_>>();
        let mut selected = presets
            .iter()
            .position(|preset| *preset == seconds)
            .unwrap_or_default();
        let kit = group.kit();
        let gap = kit::metrics().space_md;
        let timeout_w = kit.scaled(TIMEOUT_W);
        let switch_w = kit.scaled(40.0);
        let title = i18n.text(title);
        let description = i18n.text(description);
        let (toggled, picked) = group.row(
            title,
            Some(description),
            editable,
            timeout_w + gap + switch_w,
            |f, kit| {
                f.row()
                    .with_opts(&LayoutOpts {
                        gap,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        let picked = if enabled {
                            kit::choice(
                                f,
                                kit,
                                &format!("{id}-timeout"),
                                &mut selected,
                                &items,
                                timeout_w,
                                !editable,
                            )
                        } else {
                            f.spacer(timeout_w);
                            false
                        };
                        let toggled = kit::switch(
                            f,
                            kit,
                            id,
                            Name {
                                title,
                                description: Some(description),
                            },
                            &mut enabled,
                            !editable,
                        );
                        (toggled, picked)
                    })
                    .1
            },
        );
        if toggled {
            self.toggle_stage(stage, enabled);
            self.touched = true;
        } else if picked && let Some(preset) = presets.get(selected) {
            *self.stage_seconds(stage) = *preset;
            self.normalize_after(stage);
            self.touched = true;
        }
    }
}

fn timeout_presets(current: u32) -> Vec<u32> {
    let mut presets = vec![
        60,
        120,
        300,
        600,
        660,
        900,
        1_800,
        2_700,
        3_600,
        7_200,
        14_400,
        28_800,
        43_200,
        86_400,
        259_200,
        IdleSettings::MAX_TIMEOUT_SECONDS,
    ];
    if current != 0 && !presets.contains(&current) {
        presets.push(current);
        presets.sort_unstable();
    }
    presets
}

fn format_duration(seconds: u32, i18n: &Localizer) -> String {
    if i18n.language() == tessera_i18n::Language::SimplifiedChinese {
        if seconds.is_multiple_of(86_400) {
            format!("闲置 {} 天后", seconds / 86_400)
        } else if seconds.is_multiple_of(3_600) {
            format!("闲置 {} 小时后", seconds / 3_600)
        } else if seconds.is_multiple_of(60) {
            format!("闲置 {} 分钟后", seconds / 60)
        } else {
            format!("闲置 {seconds} 秒后")
        }
    } else {
        let (amount, unit) = if seconds.is_multiple_of(86_400) {
            (seconds / 86_400, "day")
        } else if seconds.is_multiple_of(3_600) {
            (seconds / 3_600, "hour")
        } else if seconds.is_multiple_of(60) {
            (seconds / 60, "minute")
        } else {
            (seconds, "second")
        };
        format!(
            "After {amount} {unit}{}",
            if amount == 1 { "" } else { "s" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(idle: IdleSettings) -> SettingsSnapshot {
        SettingsSnapshot {
            idle,
            ..SettingsSnapshot::default()
        }
    }

    #[test]
    fn editing_a_value_back_leaves_nothing_to_apply() {
        let mut module = PowerModule::new();
        let original = module.draft.dim_percent;
        module.draft.dim_percent = original.saturating_add(10);
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);
        module.draft.dim_percent = original;
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn an_invalid_draft_is_reported_and_never_applied() {
        let mut module = PowerModule::new();
        module.draft.lock_after_seconds = 0;
        module.draft.display_off_after_seconds = 600;
        module.touched = true;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::InvalidPowerSettings)
        );
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert!(out.actions.is_empty());
    }

    #[test]
    fn applying_emits_once_and_clears_the_bar() {
        let mut module = PowerModule::new();
        module.draft.dim_percent = module.draft.dim_percent.saturating_add(5);
        module.touched = true;
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        module.apply(&mut out);
        assert_eq!(out.actions.len(), 1);
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn a_snapshot_replaces_an_untouched_draft_and_spares_a_pending_one() {
        let mut module = PowerModule::new();
        let mut external = IdleSettings::default();
        external.dim_percent = external.dim_percent.saturating_add(7);
        module.update_settings(&snapshot(external));
        assert_eq!(
            module.draft, external,
            "untouched drafts follow the desktop"
        );

        module.draft.dim_percent = 3;
        module.touched = true;
        let mut newer = external;
        newer.dim_after_seconds += 60;
        module.update_settings(&snapshot(newer));
        assert_eq!(module.draft.dim_percent, 3, "a pending edit survives");
        assert_eq!(module.draft_state(), DraftState::Dirty);

        module.revert();
        assert_eq!(module.draft, newer);
    }

    #[test]
    fn moving_an_earlier_stage_preserves_security_order() {
        let mut module = PowerModule::new();
        module.draft.dim_after_seconds = 700;
        module.normalize_after(0);
        assert!(module.draft.lock_after_seconds > module.draft.dim_after_seconds);
        assert!(module.draft.validate().is_ok());
    }

    #[test]
    fn disabling_lock_also_disables_power_transitions() {
        let mut module = PowerModule::new();
        module.toggle_stage(1, false);
        assert_eq!(module.draft.lock_after_seconds, 0);
        assert_eq!(module.draft.display_off_after_seconds, 0);
        assert_eq!(module.draft.suspend_after_seconds, 0);
        assert!(module.draft.validate().is_ok());
    }

    #[test]
    fn custom_timeout_is_preserved_as_a_selectable_preset() {
        let presets = timeout_presets(737);
        assert!(presets.contains(&737));
        assert!(presets.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn duration_format_does_not_round_custom_seconds() {
        let i18n = Localizer::new("en-US");
        assert_eq!(format_duration(737, &i18n), "After 737 seconds");
    }

    #[test]
    fn selecting_the_maximum_timeout_disables_impossible_later_stages() {
        let mut module = PowerModule::new();
        module.draft.dim_after_seconds = IdleSettings::MAX_TIMEOUT_SECONDS;
        module.normalize_after(0);
        assert_eq!(module.draft.lock_after_seconds, 0);
        assert_eq!(module.draft.display_off_after_seconds, 0);
        assert_eq!(module.draft.suspend_after_seconds, 0);
        assert!(module.draft.validate().is_ok());
    }
}
