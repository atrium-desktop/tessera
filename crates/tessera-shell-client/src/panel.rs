//! Events the compositor sends on the panel role: configuration and the
//! presentation commands only it can originate (ADR-0297).

use wayland_client::{Connection, Dispatch, QueueHandle};

use crate::app::App;
use crate::protocol::tessera_shell_panel_v1::{self, TesseraShellPanelV1};

impl Dispatch<TesseraShellPanelV1, ()> for App {
    fn event(
        app: &mut Self,
        panel: &TesseraShellPanelV1,
        event: tessera_shell_panel_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            tessera_shell_panel_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                panel.ack_configure(serial);
                app.logical_size = Some((width.max(1), height.max(1)));
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::ShowOsd {
                kind,
                title,
                detail,
                level,
                critical,
            } => {
                let Some(kind) = osd_kind(kind) else {
                    log::warn!("shell: unknown OSD kind");
                    return;
                };
                app.shell.show_osd(tessera_shell::component::OsdParams {
                    kind,
                    title,
                    detail: (!detail.is_empty()).then_some(detail),
                    level: u8::try_from(level).ok(),
                    critical: critical != 0,
                });
                app.dirty = true;
            }
            // Retired in version 5: the Glance HUD observes workspace
            // switches itself (ADR-0312). The compositor never sends it.
            tessera_shell_panel_v1::Event::ShowGlance => {}
            tessera_shell_panel_v1::Event::BatteryAlert { percent, critical } => {
                app.shell
                    .start_battery_alert(tessera_shell::component::BatteryAlertParams {
                        percent: u8::try_from(percent.min(100)).unwrap_or(100),
                        critical: critical != 0,
                    });
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::BatteryAlertCancel => {
                app.shell.cancel_battery_alert();
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::Present { surface, mode } => {
                use tessera_shell_panel_v1::{PresentMode, Surface};
                let (Ok(surface), Ok(mode)) = (surface.into_result(), mode.into_result()) else {
                    log::warn!("shell: unknown present request");
                    return;
                };
                let shell = &mut app.shell;
                match (surface, mode) {
                    (Surface::ControlCenter, PresentMode::Toggle) => shell.toggle_control_center(),
                    (Surface::ControlCenter, PresentMode::Open) => shell.open_control_center(),
                    (Surface::ControlCenter, PresentMode::Close) => shell.close_control_center(),
                    (Surface::Notifications, PresentMode::Toggle) => shell.toggle_notifications(),
                    (Surface::Notifications, PresentMode::Open) => shell.open_notifications(),
                    (Surface::Notifications, PresentMode::Close) => shell.close_notifications(),
                    (Surface::Pivot, PresentMode::Toggle) => shell.toggle_pivot(),
                    (Surface::Pivot, PresentMode::Open) => shell.open_pivot(),
                    (Surface::Pivot, PresentMode::Close) => shell.close_pivot(),
                    (Surface::Glance, PresentMode::Toggle) => shell.toggle_glance_hud(),
                    (Surface::Glance, PresentMode::Open) => shell.open_glance_hud(),
                    (Surface::Glance, PresentMode::Close) => shell.close_glance_hud(),
                }
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::SummonDock { slot } => {
                use tessera_desktop::hot_zone::HotZoneSlot;
                use tessera_shell_panel_v1::HotZoneSlot as Wire;
                let Ok(slot) = slot.into_result() else {
                    log::warn!("shell: unknown hot zone slot");
                    return;
                };
                app.shell.summon_dock(match slot {
                    Wire::Top => HotZoneSlot::Top,
                    Wire::Bottom => HotZoneSlot::Bottom,
                    Wire::Left => HotZoneSlot::Left,
                    Wire::Right => HotZoneSlot::Right,
                    Wire::TopLeft => HotZoneSlot::TopLeft,
                    Wire::TopRight => HotZoneSlot::TopRight,
                    Wire::BottomLeft => HotZoneSlot::BottomLeft,
                    Wire::BottomRight => HotZoneSlot::BottomRight,
                });
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::DismissModal => {
                app.shell.dismiss_modal_overlays();
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::Ping { serial } => panel.pong(serial),
            tessera_shell_panel_v1::Event::Closed => {
                log::info!("shell: the compositor withdrew the panel");
                app.exit = true;
            }
        }
    }
}

fn osd_kind(
    kind: wayland_client::WEnum<tessera_shell_panel_v1::OsdKind>,
) -> Option<tessera_shell::component::OsdKind> {
    use tessera_shell::component::OsdKind;
    use tessera_shell_panel_v1::OsdKind as Wire;
    Some(match kind.into_result().ok()? {
        Wire::Battery => OsdKind::Battery,
        Wire::Wireless => OsdKind::Wireless,
        Wire::Bluetooth => OsdKind::Bluetooth,
        Wire::Output => OsdKind::Output,
        Wire::Volume => OsdKind::Volume,
        Wire::Brightness => OsdKind::Brightness,
    })
}
