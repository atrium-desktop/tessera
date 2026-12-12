//! The work-mode switch: how the session behaves when idle.

use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::BatteryStatus;

fn battery_gauge(f: &mut Frame, battery: BatteryStatus, color: Color) {
    if battery.charging {
        f.icon(Glyph::BatteryCharging.id(), 20.0);
        return;
    }
    f.row()
        .with_opts(&LayoutOpts {
            width: 18.0,
            height: 11.0,
            border: color,
            border_width: 1.25,
            padding: optics_ui::Insets::all(2.5),
            corner_radii: optics_ui::CornerRadii::uniform(3.5),
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            if battery.percent > 0 {
                f.row()
                    .with_opts(&LayoutOpts {
                        width: (13.0 * f32::from(battery.percent.min(100)) / 100.0).max(1.0),
                        height: 6.0,
                        bg: color,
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
            height: 4.0,
            bg: color,
            corner_radii: optics_ui::CornerRadii::uniform(0.75),
            ..Default::default()
        })
        .show(|_| {});
}

/// Keep the host's battery reading independent of the session idle policy.
fn battery_reading(status: &SystemStatus, i18n: &Localizer) -> Option<(BatteryStatus, String)> {
    let battery = status.battery?;
    let mut label = if battery.charging {
        i18n.charging_battery(battery.percent)
    } else {
        format!("{}%", battery.percent)
    };
    if status.power.power_saver {
        label.push_str(" · ");
        label.push_str(i18n.text(Message::MaterialLimitPowerSaver));
    }
    Some((battery, label))
}

impl ControlCenter {
    pub(crate) fn render_work_mode(
        &mut self,
        f: &mut Frame,
        area: Rect,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let scale = self.design.typography;
        let base = themes::hud(&hud);
        let muted = themes::hud_muted(base, &hud);
        let width = area.w;
        f.column()
            .with_opts(&LayoutOpts {
                width,
                height: area.h,
                gap: 6.0,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                if area.h > SEGMENTS_H {
                    f.row()
                        .with_opts(&LayoutOpts {
                            width,
                            height: 20.0,
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|f| {
                            let title = i18n.text(Message::PowerIdleStages);
                            f.set_theme(base);
                            display_label(f, title, scale.body);
                            f.flex(1.0);
                            f.spacer(0.0);
                            if let Some((battery, label)) = battery_reading(&self.status, i18n) {
                                f.set_theme(muted);
                                let budget =
                                    (width - measure(f, title, scale.body) - 40.0).max(1.0);
                                let label = ellipsize(f, &label, scale.label, budget);
                                battery_gauge(
                                    f,
                                    battery,
                                    if self.status.power.power_saver {
                                        hud.accent
                                    } else {
                                        hud.text_muted
                                    },
                                );
                                f.spacer(6.0);
                                secondary_label(f, &label, scale.label);
                            }
                        });
                }
                self.render_segments(f, width, i18n, out);
                if area.h >= WORK_MODE_H {
                    f.set_theme(muted);
                    let hint = i18n.text(power_mode_hint(self.status.power_mode));
                    let hint = ellipsize(f, hint, scale.label, width);
                    f.centered(width, 20.0, |f| secondary_label(f, &hint, scale.label));
                }
            });
        f.set_theme(base);
    }

    /// A segmented control over the session power modes. The selection
    /// highlight follows the shared under-damped indicator spring: each
    /// segment's highlight strength is its closeness to the spring's position,
    /// so a switch cross-fades from the old segment to the new one with the
    /// same light settle every segmented control in the shell has.
    fn render_segments(
        &mut self,
        f: &mut Frame,
        width: f32,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let current = self.status.power_mode;
        let position = self.work_mode_indicator.spring.value;
        let inset = 4.0;
        let segment_w = ((width - inset * 2.0) / PowerMode::ALL.len() as f32).max(1.0);
        let segment_h = SEGMENTS_H - inset * 2.0;
        let original = f.theme();
        let mut chosen: Option<PowerMode> = None;
        let mut hovered: Option<(Tip, Rect)> = None;
        f.row()
            .with_opts(&LayoutOpts {
                width,
                height: SEGMENTS_H,
                padding: optics_ui::Insets::all(inset),
                corner_radii: optics_ui::CornerRadii::uniform(SEGMENTS_H * 0.5),
                bg: hud.surface_recessed,
                cross: Align::Center,
                ..Default::default()
            })
            .show(|f| {
                for (index, mode) in PowerMode::ALL.iter().enumerate() {
                    let strength = (1.0 - (position - index as f32).abs()).clamp(0.0, 1.0);
                    let label = i18n.text(match mode {
                        PowerMode::Balanced => Message::PowerModeBalanced,
                        PowerMode::Awake => Message::PowerModeAwake,
                        PowerMode::Secure => Message::PowerModeSecure,
                    });
                    let fg = if *mode == current {
                        hud.text
                    } else {
                        hud.text_muted
                    };
                    f.set_theme(themes::hud(&hud).with_fg(fg));
                    let (response, _) = f
                        .row()
                        .with_opts(&LayoutOpts {
                            width: segment_w,
                            height: segment_h,
                            corner_radii: optics_ui::CornerRadii::uniform(segment_h * 0.5),
                            cross: Align::Center,
                            bg: hud
                                .selection_surface
                                .with_alpha((strength * 255.0).round() as u8),
                            ..Default::default()
                        })
                        .id_label(&format!("control-center-work-mode-{index}"), label)
                        .show(|f| {
                            f.centered(segment_w, segment_h, |f| {
                                let fitted = ellipsize(
                                    f,
                                    label,
                                    type_scale.label,
                                    (segment_w - 8.0).max(1.0),
                                );
                                display_label(f, &fitted, type_scale.label);
                            });
                        });
                    if response.clicked && *mode != current {
                        chosen = Some(*mode);
                    }
                    if response.hovered {
                        hovered = Some((Tip::WorkMode(index), response.rect));
                    }
                }
            });
        f.set_theme(original);
        if let Some((tip, anchor)) = hovered {
            self.hover_tip(tip, anchor);
        }
        if let Some(mode) = chosen {
            out.system_actions.push(SystemAction::SetPowerMode { mode });
        }
    }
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
    });
    for mode in PowerMode::ALL {
        status.power_mode = mode;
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
    });
    assert_eq!(
        battery_reading(&status, &Localizer::new("zh-CN")),
        Some((status.battery.unwrap(), "51% · 充电中".into()))
    );
}
