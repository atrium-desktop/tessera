//! Locale negotiation and translated shell messages.
//!
//! The translated text is embedded in the binary, so chrome never performs
//! filesystem I/O while rendering, and it is generated from the locale
//! catalogs into ordinary `match` tables, so reading a message costs a
//! branch, not a parse or a hash lookup.
//!
//! The message set is not a hand-maintained enum. `crates/tessera-i18n/locales/*.toml`
//! is the single source of truth, `xtask i18n` renders [`Message`] and the two
//! language tables from it, and `xtask i18n` fails closed when the committed
//! module and the catalogs drift. That deletes the entire class of defect where
//! a translation key exists in one language, is unreachable from code, or
//! expects a runtime value no method supplies (ADR-0283).

mod messages;

use std::fmt::Display;

pub use messages::Message;

/// A supported output language.
///
/// Adding one requires a catalog file under `locales/` and an entry in
/// `xtask/src/tasks/i18n.rs`, which then regenerates every `Message` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    SimplifiedChinese,
}

impl Language {
    /// Every supported language, for tests and host integration.
    pub const ALL: [Language; 2] = [Language::English, Language::SimplifiedChinese];

    /// The language's catalog table, i.e. the generated `match` for it.
    fn table(self) -> fn(Message) -> &'static str {
        match self {
            Language::English => messages::english,
            Language::SimplifiedChinese => messages::simplified_chinese,
        }
    }

    /// Negotiate a supported language from a POSIX locale or BCP-47 tag.
    /// Unknown locales fall back to English. Traditional-Chinese regions do
    /// not fall through to the Simplified-Chinese catalog.
    pub fn from_locale(locale: &str) -> Language {
        let base = locale
            .split('@')
            .next()
            .unwrap_or(locale)
            .split('.')
            .next()
            .unwrap_or(locale)
            .replace('_', "-")
            .to_ascii_lowercase();
        let subtags: Vec<&str> = base.split('-').filter(|part| !part.is_empty()).collect();
        match subtags.first().copied() {
            Some("en") => Language::English,
            Some("zh")
                if !subtags
                    .iter()
                    .any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo")) =>
            {
                Language::SimplifiedChinese
            }
            _ => Language::English,
        }
    }

    /// Resolve the process locale using the POSIX message-locale precedence.
    pub fn from_env() -> Language {
        for variable in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(value) = std::env::var(variable)
                .ok()
                .filter(|value| !value.trim().is_empty())
            {
                return Language::from_locale(&value);
            }
        }
        Language::English
    }

    /// Canonical locale tag for logging, diagnostics, and host integration.
    pub fn locale(self) -> &'static str {
        match self {
            Language::English => "en-US",
            Language::SimplifiedChinese => "zh-CN",
        }
    }
}

/// Lightweight locale handle passed to chrome components for each frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Localizer {
    language: Language,
}

impl Localizer {
    pub fn new(locale: &str) -> Localizer {
        Localizer {
            language: Language::from_locale(locale),
        }
    }

    pub fn from_language(language: Language) -> Localizer {
        Localizer { language }
    }

    pub fn from_env() -> Localizer {
        Localizer::from_language(Language::from_env())
    }

    pub fn language(self) -> Language {
        self.language
    }

    pub fn locale(self) -> &'static str {
        self.language.locale()
    }

    /// Resolve a message whose translation has no runtime values.
    ///
    /// A message that declares `{placeholders}` must be read through the
    /// matching interpolation method below; `xtask i18n` proves that pairing at
    /// generation time, so a literal `{count}` cannot reach the screen.
    pub fn text(self, message: Message) -> &'static str {
        (self.language.table())(message)
    }

    /// The message for `message` with `{name}` replaced by `value`.
    ///
    /// Deliberately `pub(crate)`: the generator proves that each named
    /// interpolation method fills exactly the placeholders its message
    /// declares, and a public generic form would let a caller pass a name no
    /// gate checked, rendering a literal `{count}`. A new parameterized message
    /// therefore costs one named method here plus one `INTERPOLATIONS` entry in
    /// `xtask i18n`.
    fn text_with(self, message: Message, name: &str, value: impl Display) -> String {
        interpolate(self.text(message), name, value)
    }

    /// Format the locale-aware launcher result count.
    pub fn application_count(self, count: usize) -> String {
        match count {
            0 => self.text(Message::NoApplicationsFound).to_owned(),
            1 => self.text(Message::OneApplication).to_owned(),
            _ => self.text_with(Message::ManyApplications, "count", count),
        }
    }

    pub fn recent_notification_count(self, count: usize) -> String {
        if count == 1 {
            self.text(Message::OneRecentNotification).to_owned()
        } else {
            self.text_with(Message::ManyRecentNotifications, "count", count)
        }
    }

    pub fn agent_workspace_count(self, count: usize) -> String {
        self.text_with(Message::ManyAgentWorkspaces, "count", count)
    }

    pub fn muted_volume(self, level: u8) -> String {
        self.text_with(Message::MutedWithLevel, "level", level)
    }

    pub fn charging_battery(self, percent: u8) -> String {
        self.text_with(Message::ChargingWithLevel, "percent", percent)
    }

    /// The transient OSD headline for a volume level.
    pub fn volume_level(self, level: u8) -> String {
        self.text_with(Message::OsdVolumeLevel, "level", level)
    }

    /// The transient OSD headline for a brightness level.
    pub fn brightness_level(self, level: u8) -> String {
        self.text_with(Message::OsdBrightnessLevel, "level", level)
    }

    /// The transient OSD headline for a wireless link change.
    pub fn wireless_enabled(self) -> String {
        self.text(Message::OsdWirelessEnabled).to_owned()
    }

    /// The transient OSD headline for a wireless link going down.
    pub fn wireless_disabled(self) -> String {
        self.text(Message::OsdWirelessDisabled).to_owned()
    }

    /// The transient OSD headline for a Bluetooth radio turning on.
    pub fn bluetooth_enabled(self) -> String {
        self.text(Message::OsdBluetoothEnabled).to_owned()
    }

    /// The transient OSD headline for a Bluetooth radio turning off.
    pub fn bluetooth_disabled(self) -> String {
        self.text(Message::OsdBluetoothDisabled).to_owned()
    }

    /// A Bluetooth request failed on the worker.
    pub fn bluetooth_failed(self) -> String {
        self.text(Message::OsdBluetoothFailed).to_owned()
    }

    /// The transient OSD headline for playback moving to another output
    /// (ADR-0215). The output's own name is the detail, because two outputs
    /// of the same kind (two HDMI ports) differ only by name.
    pub fn audio_output(self, name: &str) -> String {
        self.text_with(Message::OsdAudioOutput, "name", name)
    }

    /// The transient OSD headline for a battery level worth mentioning. The
    /// wording escalates only for the threshold that ends the session; the
    /// caller decides which tier it is reporting.
    pub fn osd_battery_low(self, percent: u8, critical: bool) -> String {
        self.text_with(
            if critical {
                Message::OsdBatteryCritical
            } else {
                Message::OsdBatteryLow
            },
            "percent",
            percent,
        )
    }

    /// The transient OSD headline for external power being connected or
    /// disconnected. Distinguishes active charging from a full or
    /// charge-limited battery that is still on external power.
    pub fn osd_power_source(self, on_battery: bool, charging: bool, percent: u8) -> String {
        let message = if on_battery {
            Message::OsdPowerOnBattery
        } else if charging {
            Message::OsdPowerCharging
        } else {
            Message::OsdPowerPluggedIn
        };
        self.text_with(message, "percent", percent)
    }

    /// The Skylight HUD's workspace position on its output (ADR-0255).
    pub fn skylight_workspace_position(self, current: usize, total: usize) -> String {
        let current = self.text_with(Message::SkylightWorkspacePosition, "current", current);
        interpolate(&current, "total", total)
    }

    /// Settings' note when a ceiling lowered the chrome material: what is
    /// drawn right now and why (ADR-0252).
    pub fn material_drawn_as(self, material: &str, reason: &str) -> String {
        let material = self.text_with(Message::MaterialDrawnAs, "material", material);
        interpolate(&material, "reason", reason)
    }

    /// A short duration as a person reads it: `"40 min"`, `"2 h"`,
    /// `"2 h 15 min"`.
    pub fn duration(self, minutes: u16) -> String {
        let (hours, minutes) = (minutes / 60, minutes % 60);
        match (hours, minutes) {
            (0, minutes) => self.text_with(Message::DurationMinutes, "minutes", minutes),
            (hours, 0) => self.text_with(Message::DurationHours, "hours", hours),
            (hours, minutes) => {
                let text = self.text_with(Message::DurationHoursMinutes, "hours", hours);
                interpolate(&text, "minutes", minutes)
            }
        }
    }

    /// How long the battery lasts at the present draw (ADR-0312).
    pub fn battery_time_left(self, minutes: u16) -> String {
        self.text_with(Message::BatteryTimeLeft, "time", self.duration(minutes))
    }

    /// How long until the battery is full at the present charge rate.
    pub fn battery_time_to_full(self, minutes: u16) -> String {
        self.text_with(Message::BatteryTimeToFull, "time", self.duration(minutes))
    }
}

impl Default for Localizer {
    fn default() -> Self {
        Localizer::from_env()
    }
}

/// Replace every `{name}` in `template` with `value`.
fn interpolate(template: &str, name: &str, value: impl Display) -> String {
    template.replace(&format!("{{{name}}}"), &value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_posix_and_bcp47_locale_forms() {
        assert_eq!(
            Language::from_locale("zh_CN.UTF-8"),
            Language::SimplifiedChinese
        );
        assert_eq!(
            Language::from_locale("zh-Hans-CN"),
            Language::SimplifiedChinese
        );
        assert_eq!(Language::from_locale("zh-TW"), Language::English);
        assert_eq!(Language::from_locale("fr-FR"), Language::English);
        assert_eq!(Language::from_locale("C.UTF-8"), Language::English);
    }

    #[test]
    fn every_language_has_a_canonical_tag() {
        for language in Language::ALL {
            assert!(!language.locale().is_empty());
            assert_eq!(language.locale(), language.locale());
        }
    }

    /// The invariant the generator establishes: every message resolves to
    /// non-empty, distinct text in every declared language, except the names
    /// the translation guidelines deliberately leave untranslated (which
    /// `xtask i18n` tracks in its `LOCALE_INVARIANT` table and validates).
    ///
    /// This test pins the runtime consequence — a blank table entry, or a table
    /// that silently returns the other language, is a defect — without
    /// duplicating the generator's policy list.
    #[test]
    fn every_message_resolves_in_every_language() {
        let english = Localizer::from_language(Language::English);
        let chinese = Localizer::from_language(Language::SimplifiedChinese);
        for message in Message::ALL {
            assert!(
                !english.text(message).trim().is_empty(),
                "{} has no English text",
                message.key()
            );
            assert!(
                !chinese.text(message).trim().is_empty(),
                "{} has no Chinese text",
                message.key()
            );
        }
        // Only brand and protocol names may coincide. `xtask i18n` is the
        // authority on which ones and rejects every other duplication; this
        // asserts the shipped table agrees with it.
        let identical: Vec<&str> = Message::ALL
            .into_iter()
            .filter(|message| english.text(*message) == chinese.text(*message))
            .map(Message::key)
            .collect();
        assert_eq!(
            identical,
            ["wifi"],
            "unexpected untranslated messages: {identical:?}"
        );
    }

    #[test]
    fn both_embedded_catalogs_are_complete_and_format_values() {
        let en = Localizer::new("en-US");
        let zh = Localizer::new("zh-CN");
        assert_eq!(en.text(Message::SearchApplications), "Search applications");
        assert_eq!(zh.text(Message::SearchApplications), "搜索应用");
        // The control center's detail pages were shipping a hardcoded English
        // "Back" in five places while every other string on the same row was
        // translated. Pinned here so the key cannot be dropped again.
        assert_eq!(en.text(Message::Back), "Back");
        assert_eq!(zh.text(Message::Back), "返回");
        assert_eq!(en.text(Message::CategoryDevelopment), "Dev");
        assert_eq!(zh.text(Message::CategoryDevelopment), "开发");
        assert_eq!(en.application_count(2), "2 applications");
        assert_eq!(zh.application_count(2), "2 个应用");
        assert_eq!(en.application_count(0), "No applications found");
        assert_eq!(en.application_count(1), "1 application");
        assert_eq!(en.recent_notification_count(1), "1 recent notification");
        assert_eq!(zh.charging_battery(80), "80% · 充电中");
        assert_eq!(en.osd_power_source(false, true, 64), "Charging · 64%");
        assert_eq!(en.osd_power_source(false, false, 80), "Plugged in · 80%");
        assert_eq!(en.osd_power_source(true, false, 64), "On battery · 64%");
        assert_eq!(zh.osd_power_source(false, true, 64), "正在充电 · 64%");
        assert_eq!(zh.osd_power_source(false, false, 80), "已接通电源 · 80%");
        assert_eq!(zh.osd_power_source(true, false, 64), "使用电池 · 64%");
        assert_eq!(en.text(Message::AgentPointerMove), "Pointer move");
        assert_eq!(zh.text(Message::AgentKeyboard), "键盘输入");
        assert_eq!(zh.text(Message::NoActiveAgentWorkspaces), "暂无活动工作区");
        assert_eq!(en.agent_workspace_count(2), "2 workspaces");
        assert_eq!(en.skylight_workspace_position(2, 4), "Workspace 2/4");
        assert_eq!(en.battery_time_left(40), "40 min left");
        assert_eq!(en.battery_time_left(120), "2 h left");
        assert_eq!(en.battery_time_to_full(135), "Full in 2 h 15 min");
        assert_eq!(zh.battery_time_left(135), "剩余 2 小时 15 分钟");
        assert_eq!(zh.battery_time_to_full(30), "30 分钟后充满");
        assert_eq!(zh.skylight_workspace_position(1, 1), "工作区 1/1");
        assert_eq!(en.text(Message::QuickControls), "Quick Controls");
        assert_eq!(zh.text(Message::QuickControls), "快捷控制");
        assert_eq!(en.text(Message::NotPlaying), "Not Playing");
        assert_eq!(zh.text(Message::NowPlaying), "正在播放");
        assert_eq!(en.text(Message::Network), "Network");
        assert_eq!(zh.text(Message::Network), "网络");
        assert_eq!(en.text(Message::Offline), "Offline");
        assert_eq!(zh.text(Message::Offline), "离线");
        assert_eq!(en.text(Message::On), "On");
        assert_eq!(zh.text(Message::On), "开");
        assert_eq!(en.text(Message::Off), "Off");
        assert_eq!(zh.text(Message::Off), "关");
    }
}
