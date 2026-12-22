use optics_ui::TextBuf;
use optics_ui::{Align, Frame, LayoutOpts};
use tessera_design::icons::Glyph;
use tessera_desktop::power::{PowerProfile, PowerProfiles};
use tessera_desktop::settings::IdleSettings;
use tessera_desktop::settings::SettingsAction;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::{Localizer, Message};

use crate::kit::{self, ControlState, Group, Name, SliderSpec};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};

/// Width of a stage's timeout menu at 1× text scale.
const TIMEOUT_W: f32 = 168.0;

pub(crate) const POWER_MODULE_ID: ModuleId = ModuleId::new("power");

/// The entire collection is one transaction. The power-source tab is
/// editor state only. Changing it never changes the actual power source.
pub(crate) struct PowerModule {
    authoritative: PowerProfiles,
    draft: PowerProfiles,
    index: usize,
    battery: bool,
    name: TextBuf,
    custom: Option<(usize, TextBuf)>,
    conflict: bool,
}

impl PowerModule {
    pub(crate) fn new() -> Self {
        let draft = PowerProfiles::default();
        Self {
            authoritative: draft.clone(),
            index: 0,
            battery: false,
            custom: None,
            conflict: false,
            name: TextBuf::new(161, &draft.active),
            draft,
        }
    }

    fn select(&mut self, index: usize) {
        self.custom = None;
        self.index = index;
        self.draft
            .active
            .clone_from(&self.draft.profiles[index].name);
        self.name.set(&self.draft.active);
    }

    fn reset_editor(&mut self) {
        self.conflict = false;
        self.draft.clone_from(&self.authoritative);
        self.select(
            self.draft
                .profiles
                .iter()
                .position(|p| p.name == self.draft.active)
                .unwrap_or(0),
        );
    }

    fn duplicate(&mut self) {
        let mut copy = self.draft.profiles[self.index].clone();
        for n in 1..=PowerProfiles::LIMIT {
            let name = format!("profile-{n}");
            if self.draft.find(&name).is_none() {
                copy.name = name;
                self.draft.profiles.push(copy);
                self.select(self.draft.profiles.len() - 1);
                return;
            }
        }
    }

    fn policy(&self) -> IdleSettings {
        self.draft.profiles[self.index].policy(self.battery)
    }

    fn policy_mut(&mut self) -> &mut IdleSettings {
        let p = &mut self.draft.profiles[self.index];
        if self.battery {
            &mut p.battery
        } else {
            &mut p.plugged_in
        }
    }

    fn reset_values(&mut self, both: bool) {
        self.custom = None;
        let defaults = PowerProfile::recommended();
        if both {
            let p = &mut self.draft.profiles[self.index];
            p.plugged_in = defaults.plugged_in;
            p.battery = defaults.battery;
        } else {
            *self.policy_mut() = defaults.policy(self.battery);
        }
    }

    fn profiles(&mut self, frame: &mut Frame, kit: &Kit) {
        let i = kit.i18n();
        kit.group(
            frame,
            "power-profiles",
            None,
            Some(i.text(Message::PowerProfileHint)),
            |group| {
                let names = self
                    .draft
                    .profiles
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>();
                let mut index = self.index;
                if group.choice(
                    "profile-selection",
                    i.text(Message::PowerProfile),
                    None,
                    &mut index,
                    &names,
                    true,
                ) {
                    self.select(index);
                }
                if group.field(
                    "profile-name",
                    i.text(Message::PowerName),
                    None,
                    &mut self.name,
                    None,
                ) {
                    self.draft.active = self.name.as_str().into_owned();
                    self.draft.profiles[self.index]
                        .name
                        .clone_from(&self.draft.active);
                }
                let len = self.draft.profiles.len();
                group.row(
                    i.text(Message::PowerManage),
                    None,
                    true,
                    kit.scaled(212.0),
                    |f, k| {
                        f.row()
                            .with_opts(&LayoutOpts {
                                gap: 8.,
                                ..Default::default()
                            })
                            .show(|f| {
                                if kit::button(
                                    f,
                                    k,
                                    i.text(Message::PowerCopy),
                                    false,
                                    len >= PowerProfiles::LIMIT,
                                ) {
                                    self.duplicate();
                                }
                                if kit::button(f, k, i.text(Message::PowerDelete), false, len <= 1)
                                {
                                    self.draft.profiles.remove(self.index);
                                    self.select(self.index.saturating_sub(1));
                                }
                            });
                    },
                );
                let mut tab = usize::from(self.battery);
                if group.choice(
                    "power-source",
                    i.text(Message::PowerSource),
                    None,
                    &mut tab,
                    &[
                        i.text(Message::BatteryPluggedIn),
                        i.text(Message::MaterialOnBattery),
                    ],
                    true,
                ) {
                    self.custom = None;
                    self.battery = tab == 1;
                }
            },
        );
    }

    fn toggle_stage(&mut self, stage: usize, enabled: bool) {
        let defaults = PowerProfile::recommended().policy(self.battery);
        let fallback = [
            defaults.dim_after_seconds,
            defaults.lock_after_seconds,
            defaults.off_after_lock_seconds,
            1800,
        ][stage];
        *self.stage_seconds(stage) = if enabled { fallback } else { 0 };
        if stage == 1 && !enabled {
            self.policy_mut().suspend_after_seconds = 0;
        }
    }

    fn stage_editable(&self, stage: usize) -> bool {
        self.policy().enabled && (stage != 3 || self.policy().lock_after_seconds != 0)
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
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();

        self.profiles(frame, kit);
        kit.group(frame, "power-automatic", None, None, |group| {
            if group.switch(
                "power-automatic-idle",
                i18n.text(Message::AutomaticIdle),
                Some(i18n.text(Message::AutomaticIdleDescription)),
                &mut self.policy_mut().enabled,
                true,
            ) {
                self.custom = None;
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
                if self.policy().dim_after_seconds != 0 {
                    let mut percent = f32::from(self.policy().dim_percent);
                    let reading = format!("{}%", self.policy().dim_percent);
                    // Present but blocked while automatic idle is off: the
                    // level is kept, not unavailable.
                    if group.slider(
                        &SliderSpec {
                            id: "power-dim-level",
                            title: i18n.text(Message::DimLevel),
                            value_text: &reading,
                            range: (1.0, 100.0),
                            ends: None,
                            state: ControlState::enabled_if(self.policy().enabled),
                        },
                        &mut percent,
                    ) {
                        self.policy_mut().dim_percent = percent.round().clamp(1.0, 100.0) as u8;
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
        kit.group(
            frame,
            "power-reset",
            Some(i18n.text(Message::PowerReset)),
            Some(i18n.text(Message::PowerResetHint)),
            |group| {
                for (both, title) in [
                    (false, Message::PowerResetSource),
                    (true, Message::PowerResetAll),
                ] {
                    let label = i18n.text(title);
                    group.row(label, None, true, kit.scaled(212.), |f, k| {
                        f.push_id(label);
                        if kit::button(f, k, i18n.text(Message::PowerReset), false, false) {
                            self.reset_values(both);
                        }
                        f.pop_id();
                    });
                }
            },
        );
    }

    fn draft_state(&self) -> DraftState {
        if self.conflict {
            DraftState::Invalid(Message::PowerConflict)
        } else if self
            .custom
            .as_ref()
            .is_some_and(|(_, v)| custom_seconds(v).is_none())
        {
            DraftState::Invalid(Message::PowerSecondsHint)
        } else if self.draft == self.authoritative {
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
                settings: self.draft.clone(),
            });
            // The draft is now what the compositor holds; the confirming
            // snapshot (or a rejection's fresh one) replaces it.
            self.authoritative.clone_from(&self.draft);
        }
    }

    fn revert(&mut self) {
        self.reset_editor();
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        // Decide against the policy the draft was edited from: an untouched
        // draft, or one edited back to where it started, follows the new
        // snapshot; a pending edit survives it.
        if self.authoritative == snapshot.idle || snapshot.idle.validate().is_err() {
            return;
        }
        let pending = self.draft != self.authoritative && self.draft != snapshot.idle;
        self.conflict = pending;
        self.authoritative.clone_from(&snapshot.idle);
        if !pending {
            self.reset_editor();
        }
    }
}

impl PowerModule {
    fn stage_seconds(&mut self, stage: usize) -> &mut u32 {
        let p = self.policy_mut();
        match stage {
            0 => &mut p.dim_after_seconds,
            1 => &mut p.lock_after_seconds,
            2 => &mut p.off_after_lock_seconds,
            _ => &mut p.suspend_after_seconds,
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
        let mut items = labels.iter().map(String::as_str).collect::<Vec<_>>();
        items.push(i18n.text(Message::PowerCustom));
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
            self.custom = None;
            self.toggle_stage(stage, enabled);
        } else if picked {
            if let Some(preset) = presets.get(selected) {
                self.custom = None;
                *self.stage_seconds(stage) = *preset;
            } else {
                self.custom = Some((stage, TextBuf::new(16, &seconds.to_string())));
            }
        }
        if editable
            && enabled
            && let Some((current, buffer)) = &mut self.custom
            && *current == stage
            && group.field(
                &format!("{id}-seconds"),
                i18n.text(Message::PowerSeconds),
                Some(i18n.text(Message::PowerSecondsHint)),
                buffer,
                None,
            )
            && let Some(value) = custom_seconds(buffer)
        {
            *self.stage_seconds(stage) = value;
        }
    }
}

fn custom_seconds(buffer: &TextBuf) -> Option<u32> {
    buffer
        .as_str()
        .parse()
        .ok()
        .filter(|s| (1..=IdleSettings::MAX_TIMEOUT_SECONDS).contains(s))
}

fn timeout_presets(current: u32) -> Vec<u32> {
    let mut presets = vec![
        5,
        10,
        15,
        30,
        60,
        120,
        180,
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
            format!("{} 天后", seconds / 86_400)
        } else if seconds.is_multiple_of(3_600) {
            format!("{} 小时后", seconds / 3_600)
        } else if seconds.is_multiple_of(60) {
            format!("{} 分钟后", seconds / 60)
        } else {
            format!("{seconds} 秒后")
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

    #[test]
    fn editing_sources_and_copying_is_transactional() {
        let mut m = PowerModule::new();
        m.duplicate();
        m.battery = true;
        m.policy_mut().dim_percent = 7;
        m.battery = false;
        assert_eq!(m.policy().dim_percent, 30);
        assert_eq!(m.draft.profiles[0].battery.dim_percent, 20);
        assert_eq!(m.draft_state(), DraftState::Dirty);
        m.reset_values(true);
        assert_eq!(m.draft.profiles[2].battery.dim_percent, 20);
        m.revert();
        assert_eq!(m.draft, PowerProfiles::default());
    }

    #[test]
    fn invalid_timing_does_not_silently_disable_lock() {
        let mut m = PowerModule::new();
        m.policy_mut().dim_after_seconds = IdleSettings::MAX_TIMEOUT_SECONDS;
        assert_eq!(m.policy().lock_after_seconds, 600);
        assert_eq!(
            m.draft_state(),
            DraftState::Invalid(Message::InvalidPowerSettings)
        );
        let mut out = ModuleEvents::default();
        m.apply(&mut out);
        assert!(out.actions.is_empty());
    }

    #[test]
    fn manual_lock_still_blanks_with_automatic_lock_off() {
        let mut m = PowerModule::new();
        m.select(1);
        m.toggle_stage(1, false);
        assert_eq!(m.policy().suspend_after_seconds, 0);
        assert_eq!(m.policy().off_after_lock_seconds, 30);
        let mut out = ModuleEvents::default();
        m.apply(&mut out);
        m.apply(&mut out);
        assert_eq!(out.actions.len(), 1);
        assert_eq!(m.draft_state(), DraftState::Clean);
    }

    #[test]
    fn snapshots_do_not_discard_edits() {
        let mut m = PowerModule::new();
        m.policy_mut().dim_percent = 9;
        let mut snapshot = SettingsSnapshot::default();
        snapshot.idle.active = "energy-saver".into();
        m.update_settings(&snapshot);
        assert_eq!(m.policy().dim_percent, 9);
        assert_eq!(m.draft_state(), DraftState::Invalid(Message::PowerConflict));
        m.revert();
        assert_eq!(m.index, 1);
    }

    #[test]
    fn custom_delays_do_not_allow_zero_or_overflow() {
        for invalid in ["", "0", "604801", "42.5", "-1"] {
            assert_eq!(custom_seconds(&TextBuf::new(16, invalid)), None);
        }
        assert_eq!(custom_seconds(&TextBuf::new(16, "737")), Some(737));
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
}
