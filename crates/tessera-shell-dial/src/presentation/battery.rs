//! Read-only host battery status in the controls header.

use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{BatteryStatus, BatteryTime};

pub(super) fn battery_gauge(
    f: &mut Frame,
    battery: BatteryStatus,
    color: Color,
    fill_color: Color,
) {
    f.row()
        .with_opts(&LayoutOpts {
            width: 18.0,
            height: 11.0,
            border: color,
            border_width: 1.25,
            padding: optics_ui::Insets::all(2.0),
            corner_radii: optics_ui::CornerRadii::uniform(3.5),
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            if battery.percent > 0 {
                f.row()
                    .with_opts(&LayoutOpts {
                        width: (14.0 * f32::from(battery.percent.min(100)) / 100.0).max(1.5),
                        height: 7.0,
                        bg: fill_color,
                        corner_radii: optics_ui::CornerRadii::uniform(1.5),
                        ..Default::default()
                    })
                    .show(|_| {});
            }
        });
    f.spacer(1.0);
    f.row()
        .with_opts(&LayoutOpts {
            width: 1.5,
            height: 4.5,
            bg: color,
            corner_radii: optics_ui::CornerRadii::uniform(0.75),
            ..Default::default()
        })
        .show(|_| {});
}

pub(super) fn battery_charging_bolt(
    f: &mut Frame,
    gauge_origin: (f32, f32),
    row_height: f32,
    moat: Color,
    ink: Color,
) {
    let base = f.theme();
    let halo = 13.5;
    let halo_rect = Rect {
        x: gauge_origin.0 + (18.0 - halo) * 0.5,
        y: gauge_origin.1 + (row_height - halo) * 0.5,
        w: halo,
        h: halo,
    };
    f.place(
        "dial-battery-bolt-halo",
        &chrome_place(halo_rect, transparent()),
        |f| {
            f.set_theme(base.with_fg(moat.with_alpha(255)));
            f.centered(halo_rect.w, halo_rect.h, |f| {
                f.icon(Glyph::ChargingBoltHalo.id(), halo_rect.w)
            });
            f.set_theme(base);
        },
    );
    let bolt = 12.0;
    let bolt_rect = Rect {
        x: gauge_origin.0 + (18.0 - bolt) * 0.5,
        y: gauge_origin.1 + (row_height - bolt) * 0.5,
        w: bolt,
        h: bolt,
    };
    f.place(
        "dial-battery-bolt",
        &chrome_place(bolt_rect, transparent()),
        |f| {
            f.set_theme(base.with_fg(ink));
            f.centered(bolt_rect.w, bolt_rect.h, |f| {
                f.icon(Glyph::ChargingBolt.id(), bolt_rect.w)
            });
            f.set_theme(base);
        },
    );
}

/// Keep the host's battery reading independent of the session idle policy.
pub(super) fn battery_reading(
    status: &SystemStatus,
    i18n: &Localizer,
) -> Option<(BatteryStatus, String)> {
    let battery = status.battery?;
    // A level alone says little; the time it buys says what it means.
    let moving = battery.charging || status.power.on_battery;
    let mut label = match (battery.charging, battery.time) {
        (_, BatteryTime::Estimating) if moving => format!(
            "{}% · {}",
            battery.percent,
            i18n.text(Message::BatteryEstimating)
        ),
        (true, BatteryTime::Minutes(minutes)) => format!(
            "{}% · {}",
            battery.percent,
            i18n.battery_time_to_full(minutes)
        ),
        (true, _) => i18n.charging_battery(battery.percent),
        (false, BatteryTime::Minutes(minutes)) if status.power.on_battery => {
            format!("{}% · {}", battery.percent, i18n.battery_time_left(minutes))
        }
        (false, _) => format!("{}%", battery.percent),
    };
    if status.power.power_saver {
        label.push_str(" · ");
        label.push_str(i18n.text(Message::MaterialLimitPowerSaver));
    }
    Some((battery, label))
}

#[cfg(test)]
#[test]
fn battery_reading_follows_the_host_independently_of_idle_mode() {
    let mut status = SystemStatus::default();
    let en = Localizer::new("en-US");
    assert!(battery_reading(&status, &en).is_none());
    status.battery = Some(BatteryStatus {
        percent: 42,
        charging: false,
        time: tessera_desktop::system::BatteryTime::Unknown,
    });
    for name in ["work", "travel"] {
        status.power_profile.name = name.into();
        assert_eq!(
            battery_reading(&status, &en),
            Some((status.battery.unwrap(), "42%".into()))
        );
    }
    status.power.power_saver = true;
    assert!(
        battery_reading(&status, &en)
            .unwrap()
            .1
            .contains("power saver")
    );
    status.power.power_saver = false;
    status.battery = Some(BatteryStatus {
        percent: 51,
        charging: true,
        time: tessera_desktop::system::BatteryTime::Unknown,
    });
    assert_eq!(
        battery_reading(&status, &Localizer::new("zh-CN")),
        Some((status.battery.unwrap(), "51% · 充电中".into()))
    );
    status.battery = Some(BatteryStatus {
        percent: 51,
        charging: true,
        time: tessera_desktop::system::BatteryTime::Minutes(40),
    });
    assert_eq!(
        battery_reading(&status, &en).unwrap().1,
        "51% · Full in 40 min"
    );
    status.battery = Some(BatteryStatus {
        percent: 64,
        charging: false,
        time: tessera_desktop::system::BatteryTime::Minutes(135),
    });
    status.power.on_battery = true;
    assert_eq!(
        battery_reading(&status, &en).unwrap().1,
        "64% · 2 h 15 min left"
    );
}
