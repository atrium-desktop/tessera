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
                crate::chrome::show_osd(
                    &mut app.shell,
                    tessera_shell_skylight::OsdParams {
                        kind,
                        title,
                        detail: (!detail.is_empty()).then_some(detail),
                        level: u8::try_from(level).ok(),
                        critical: critical != 0,
                    },
                );
                app.dirty = true;
            }
            // Retired in version 5: the Skylight HUD observes workspace
            // switches itself (ADR-0312). The compositor never sends it.
            tessera_shell_panel_v1::Event::ShowSkylight => {}
            tessera_shell_panel_v1::Event::BatteryAlert { percent, critical } => {
                crate::chrome::start_battery_alert(
                    &mut app.shell,
                    tessera_shell_skylight::BatteryAlertParams {
                        percent: u8::try_from(percent.min(100)).unwrap_or(100),
                        critical: critical != 0,
                    },
                );
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::BatteryAlertCancel => {
                crate::chrome::cancel_battery_alert(&mut app.shell);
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
                    (Surface::Dial, PresentMode::Toggle) => crate::chrome::toggle_dial(shell),
                    (Surface::Dial, PresentMode::Open) => crate::chrome::open_dial(shell),
                    (Surface::Dial, PresentMode::Close) => crate::chrome::close_dial(shell),
                    (Surface::Notifications, PresentMode::Toggle) => {
                        crate::chrome::toggle_echo(shell)
                    }
                    (Surface::Notifications, PresentMode::Open) => crate::chrome::open_echo(shell),
                    (Surface::Notifications, PresentMode::Close) => {
                        crate::chrome::close_echo(shell)
                    }
                    (Surface::Pivot, PresentMode::Toggle) => crate::chrome::toggle_pivot(shell),
                    (Surface::Pivot, PresentMode::Open) => crate::chrome::open_pivot(shell),
                    (Surface::Pivot, PresentMode::Close) => crate::chrome::close_pivot(shell),
                    (Surface::Skylight, PresentMode::Toggle) => {
                        crate::chrome::toggle_skylight(shell)
                    }
                    (Surface::Skylight, PresentMode::Open) => crate::chrome::open_skylight(shell),
                    (Surface::Skylight, PresentMode::Close) => crate::chrome::close_skylight(shell),
                }
                app.dirty = true;
            }
            tessera_shell_panel_v1::Event::SummonDock { slot } => {
                use tessera_desktop::dock::DockPosition;
                use tessera_shell_panel_v1::HotZoneSlot as Wire;
                let Ok(slot) = slot.into_result() else {
                    log::warn!("shell: unknown hot zone slot");
                    return;
                };
                let edge = match slot {
                    Wire::Top => DockPosition::Top,
                    Wire::Bottom => DockPosition::Bottom,
                    Wire::Left => DockPosition::Left,
                    Wire::Right => DockPosition::Right,
                    _ => return,
                };
                crate::chrome::summon_dock(&mut app.shell, edge);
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
) -> Option<tessera_shell_skylight::OsdKind> {
    use tessera_shell_panel_v1::OsdKind as Wire;
    use tessera_shell_skylight::OsdKind;
    Some(match kind.into_result().ok()? {
        Wire::Battery => OsdKind::Battery,
        Wire::Wireless => OsdKind::Wireless,
        Wire::Bluetooth => OsdKind::Bluetooth,
        Wire::Output => OsdKind::Output,
        Wire::Volume => OsdKind::Volume,
        Wire::Brightness => OsdKind::Brightness,
        Wire::PowerConnected => OsdKind::PowerConnected,
        Wire::PowerDisconnected => OsdKind::PowerDisconnected,
    })
}
