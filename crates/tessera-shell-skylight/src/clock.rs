//! The one wall-clock formatter for shell surfaces.
//!
//! Centralizing wall-clock and lunar formatting here avoids conflicting time
//! representations across shell surfaces.

use std::cell::RefCell;

use calendrical_calculations::chinese_based::{
    Chinese, chinese_based_date_from_fixed, month_structure_for_year,
};
use calendrical_calculations::gregorian::{fixed_from_gregorian, is_leap_year, year_from_fixed};
use tessera_i18n::Language;

const LUNAR_MONTHS: [&str; 12] = [
    "正月", "二月", "三月", "四月", "五月", "六月", "七月", "八月", "九月", "十月", "冬月", "腊月",
];

const LUNAR_DAYS: [&str; 30] = [
    "初一", "初二", "初三", "初四", "初五", "初六", "初七", "初八", "初九", "初十", "十一", "十二",
    "十三", "十四", "十五", "十六", "十七", "十八", "十九", "二十", "廿一", "廿二", "廿三", "廿四",
    "廿五", "廿六", "廿七", "廿八", "廿九", "三十",
];

const ZH_WEEKDAYS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

const EN_WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const EN_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

struct LunarCacheEntry {
    key: (i32, u8, u8),
    text: String,
}

thread_local! {
    static LUNAR_CACHE: RefCell<Option<LunarCacheEntry>> = const { RefCell::new(None) };
}

fn days_in_gregorian_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Day of December (UTC+8) on which the December solstice falls for `year`,
/// using Meeus Ch. 27 Table 27.B (accurate within minutes across 1000–3000 CE).
fn december_solstice_day_cst(year: i32) -> u8 {
    let m = f64::from(year - 2000) / 1000.0;
    let jde = 2_451_900.059_52 + 365_242.740_49 * m - 0.062_23 * m * m - 0.008_23 * m * m * m
        + 0.000_32 * m * m * m * m;
    // Julian day number at UTC+8 midnight for `year-12-01` (Gregorian RD 1 = JD 1721425.5).
    let dec1_jd = fixed_from_gregorian(year, 12, 1).to_i64_date() as f64 + 1_721_424.5;
    let cst_jd = jde + 8.0 / 24.0;
    let day = (cst_jd - dec1_jd).floor() as i64 + 1;
    u8::try_from(day.clamp(19, 24)).unwrap_or(21)
}

/// Format a Gregorian date as a Simplified Chinese lunar date (e.g. `冬月十七`,
/// `闰六月初一`), computed astronomically via `calendrical_calculations`.
#[must_use]
pub fn chinese_lunar_date(year: i32, month: u8, day: u8) -> Option<String> {
    let max_day = days_in_gregorian_month(year, month);
    if max_day == 0 || day == 0 || day > max_day {
        return None;
    }
    let key = (year, month, day);
    if let Some(cached) = LUNAR_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .filter(|entry| entry.key == key)
            .map(|entry| entry.text.clone())
    }) {
        return Some(cached);
    }

    let fixed = fixed_from_gregorian(year, month, day);
    let result = chinese_based_date_from_fixed::<Chinese>(fixed);
    let leap_month = if result.year_bounds.is_leap() {
        let first = result.leap_month.map(std::num::NonZeroU8::get);
        let (_, last) = month_structure_for_year::<Chinese>(
            result.year_bounds.new_year,
            result.year_bounds.next_new_year,
        );
        if first == last {
            first
        } else {
            // Multiple months without a major solar term in the same lunar year
            // (e.g. 2033): Winter Solstice always belongs to nominal month 11
            // (冬月). If the solstice sits in ordinal month 11, no leap month
            // occurred before 冬月, so the leap month lies after it (闰冬月/闰腊月);
            // otherwise it precedes 冬月.
            let ny_year = year_from_fixed(result.year_bounds.new_year).unwrap_or(year);
            let solstice = fixed_from_gregorian(ny_year, 12, december_solstice_day_cst(ny_year));
            let solstice_month = chinese_based_date_from_fixed::<Chinese>(solstice).month;
            if solstice_month <= 11 { last } else { first }
        }
    } else {
        None
    };
    let (nominal_month, is_leap) = match leap_month {
        Some(leap) if result.month == leap => (result.month.saturating_sub(1), true),
        Some(leap) if result.month > leap => (result.month.saturating_sub(1), false),
        _ => (result.month, false),
    };
    let month_name = LUNAR_MONTHS.get(usize::from(nominal_month.checked_sub(1)?))?;
    let day_name = LUNAR_DAYS.get(usize::from(result.day.checked_sub(1)?))?;
    let formatted = if is_leap {
        format!("闰{month_name}{day_name}")
    } else {
        format!("{month_name}{day_name}")
    };

    LUNAR_CACHE.with(|cache| {
        *cache.borrow_mut() = Some(LunarCacheEntry {
            key,
            text: formatted.clone(),
        });
    });
    Some(formatted)
}

/// Format a calendar date for the active UI language without `strftime` locale
/// or padding quirks.
#[must_use]
pub fn format_date_for(
    language: Language,
    year: i32,
    month: u8,
    day: u8,
    weekday_sun0: u8,
) -> String {
    match language {
        Language::SimplifiedChinese => {
            let weekday = ZH_WEEKDAYS
                .get(usize::from(weekday_sun0))
                .copied()
                .unwrap_or("");
            match chinese_lunar_date(year, month, day) {
                Some(lunar) => format!("{month}月{day}日 周{weekday} · {lunar}"),
                None => format!("{month}月{day}日 周{weekday}"),
            }
        }
        Language::English => {
            let weekday = EN_WEEKDAYS
                .get(usize::from(weekday_sun0))
                .copied()
                .unwrap_or("");
            let month_name = month
                .checked_sub(1)
                .and_then(|i| EN_MONTHS.get(usize::from(i)))
                .copied()
                .unwrap_or("");
            format!("{weekday}, {month_name} {day}")
        }
    }
}

/// Format the current wall-clock time and date for the active UI language.
///
/// Simplified Chinese displays the native date with its astronomical lunar
/// date (`12月25日 周五 · 冬月十七`); English keeps the standard Gregorian date.
#[must_use]
pub fn clock_strings_for(language: Language) -> (String, String) {
    let mut timestamp = 0;
    unsafe {
        libc::time(&mut timestamp);
    }
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    let local = unsafe {
        if libc::localtime_r(&timestamp, local.as_mut_ptr()).is_null() {
            return ("--:--".into(), String::new());
        }
        local.assume_init()
    };
    let time = format!("{:02}:{:02}", local.tm_hour, local.tm_min);
    let year = local.tm_year + 1900;
    let month = u8::try_from(local.tm_mon + 1).unwrap_or(1);
    let day = u8::try_from(local.tm_mday).unwrap_or(1);
    let weekday = u8::try_from(local.tm_wday).unwrap_or(0);
    (time, format_date_for(language, year, month, day, weekday))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_strings_render_a_time_and_a_date() {
        let (time, date) = clock_strings_for(Language::English);
        assert!(
            time.contains(':'),
            "wall-clock time renders as HH:MM: {time}"
        );
        assert!(!date.is_empty(), "the date line renders: {date}");
        assert!(
            !date.contains("  "),
            "English date must not have double spaces on single-digit days: {date}"
        );
    }

    #[test]
    fn format_date_for_handles_single_digit_days_and_both_languages() {
        assert_eq!(
            format_date_for(Language::English, 2026, 12, 5, 6),
            "Saturday, December 5"
        );
        assert_eq!(
            format_date_for(Language::SimplifiedChinese, 2026, 12, 25, 5),
            "12月25日 周五 · 冬月十七"
        );
    }

    #[test]
    fn chinese_lunar_date_rejects_invalid_gregorian_dates() {
        assert_eq!(chinese_lunar_date(2026, 0, 1), None);
        assert_eq!(chinese_lunar_date(2026, 13, 1), None);
        assert_eq!(chinese_lunar_date(2026, 2, 29), None);
        assert!(chinese_lunar_date(2024, 2, 29).is_some());
        assert_eq!(chinese_lunar_date(2026, 4, 31), None);
    }

    #[test]
    fn chinese_lunar_date_matches_authoritative_benchmarks() {
        // 1984: leap 10th month.
        assert_eq!(
            chinese_lunar_date(1984, 11, 23).as_deref(),
            Some("闰十月初一")
        );

        // 2020: leap 4th month; 2023: leap 2nd month.
        assert_eq!(
            chinese_lunar_date(2020, 5, 23).as_deref(),
            Some("闰四月初一")
        );
        assert_eq!(
            chinese_lunar_date(2023, 3, 22).as_deref(),
            Some("闰二月初一")
        );

        // 2025: Chinese New Year, leap 6th month, and year-end.
        assert_eq!(chinese_lunar_date(2025, 1, 28).as_deref(), Some("腊月廿九"));
        assert_eq!(chinese_lunar_date(2025, 1, 29).as_deref(), Some("正月初一"));
        assert_eq!(chinese_lunar_date(2025, 7, 24).as_deref(), Some("六月三十"));
        assert_eq!(
            chinese_lunar_date(2025, 7, 25).as_deref(),
            Some("闰六月初一")
        );
        assert_eq!(chinese_lunar_date(2025, 8, 23).as_deref(), Some("七月初一"));

        // 2026: Chinese New Year and December 25.
        assert_eq!(chinese_lunar_date(2026, 2, 16).as_deref(), Some("腊月廿九"));
        assert_eq!(chinese_lunar_date(2026, 2, 17).as_deref(), Some("正月初一"));
        assert_eq!(
            chinese_lunar_date(2026, 12, 25).as_deref(),
            Some("冬月十七")
        );

        // 2028: leap 5th month; 2031: leap 3rd month.
        assert_eq!(
            chinese_lunar_date(2028, 6, 23).as_deref(),
            Some("闰五月初一")
        );
        assert_eq!(
            chinese_lunar_date(2031, 4, 22).as_deref(),
            Some("闰三月初一")
        );

        // 2033: famous leap 11th month (闰冬月) with spurious no-zhongqi months earlier in the year.
        assert_eq!(chinese_lunar_date(2033, 8, 25).as_deref(), Some("八月初一"));
        assert_eq!(
            chinese_lunar_date(2033, 11, 22).as_deref(),
            Some("冬月初一")
        );
        assert_eq!(
            chinese_lunar_date(2033, 12, 22).as_deref(),
            Some("闰冬月初一")
        );
        assert_eq!(chinese_lunar_date(2034, 1, 20).as_deref(), Some("腊月初一"));
        assert_eq!(chinese_lunar_date(2034, 2, 19).as_deref(), Some("正月初一"));
    }
}
