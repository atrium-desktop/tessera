//! The panel role state the shell requests each frame (ADR-0297): input
//! region, keyboard mode, work-area reservation, the dock's edge, and minimize
//! targets. Every value is double-buffered by the compositor and applies with
//! the frame's commit; only changes are sent.

use tessera_desktop::dock::DockPosition;
use tessera_desktop::window::WindowId;
use tessera_shell::Shell;
use wayland_client::QueueHandle;
use wayland_client::protocol::{wl_compositor::WlCompositor, wl_surface::WlSurface};

use crate::app::App;
use crate::protocol::tessera_shell_panel_v1::{Edge, KeyboardInteractivity, TesseraShellPanelV1};

/// One frame's wanted role state.
#[derive(Debug, Clone, PartialEq)]
pub struct Wanted {
    input_region: Vec<(i32, i32, i32, i32)>,
    keyboard_exclusive: bool,
    reservation: [i32; 4],
    dock: (DockPosition, bool),
    immersive: bool,
    minimize_targets: Vec<u8>,
}

/// Compute what this frame's chrome needs of the role.
pub fn wanted(shell: &Shell, display: (f32, f32), dock_position: DockPosition) -> Wanted {
    let reserved = shell.reserved();
    Wanted {
        input_region: integral_region(&shell.input_region(display)),
        keyboard_exclusive: shell.captures_keyboard(),
        reservation: [
            reserved.top.max(0),
            reserved.right.max(0),
            reserved.bottom.max(0),
            reserved.left.max(0),
        ],
        dock: (dock_position, shell.dock_expanded()),
        immersive: shell.immersive_active(),
        minimize_targets: encode_minimize_targets(&shell.minimize_targets(display)),
    }
}

/// The role state last requested of the compositor.
#[derive(Default)]
pub struct RoleState {
    sent: Option<Wanted>,
}

impl RoleState {
    /// Request whatever differs from what was last sent. Returns whether
    /// anything was requested, so the caller can commit it.
    pub fn apply(
        &mut self,
        wanted: Wanted,
        panel: &TesseraShellPanelV1,
        surface: &WlSurface,
        compositor: &WlCompositor,
        qh: &QueueHandle<App>,
    ) -> bool {
        let sent = self.sent.as_ref();
        let mut changed = false;
        if sent.is_none_or(|sent| sent.input_region != wanted.input_region) {
            let region = compositor.create_region(qh, ());
            for &(x, y, w, h) in &wanted.input_region {
                region.add(x, y, w, h);
            }
            surface.set_input_region(Some(&region));
            region.destroy();
            changed = true;
        }
        if sent.is_none_or(|sent| sent.keyboard_exclusive != wanted.keyboard_exclusive) {
            panel.set_keyboard_interactivity(if wanted.keyboard_exclusive {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            });
            changed = true;
        }
        if sent.is_none_or(|sent| sent.reservation != wanted.reservation) {
            let [top, right, bottom, left] = wanted.reservation;
            panel.set_reservation(top, right, bottom, left);
            changed = true;
        }
        if sent.is_none_or(|sent| sent.dock != wanted.dock) {
            panel.set_dock(edge(wanted.dock.0), u32::from(wanted.dock.1));
            changed = true;
        }
        if sent.is_none_or(|sent| sent.immersive != wanted.immersive) {
            panel.set_immersive(u32::from(wanted.immersive));
            changed = true;
        }
        if sent.is_none_or(|sent| sent.minimize_targets != wanted.minimize_targets) {
            panel.set_minimize_targets(wanted.minimize_targets.clone());
            changed = true;
        }
        self.sent = Some(wanted);
        changed
    }
}

fn edge(position: DockPosition) -> Edge {
    match position {
        DockPosition::Top => Edge::Top,
        DockPosition::Bottom => Edge::Bottom,
        DockPosition::Left => Edge::Left,
        DockPosition::Right => Edge::Right,
    }
}

/// Logical rectangles rounded outward to the integer input region the
/// protocol carries, so no captured point is lost to rounding.
fn integral_region(rects: &[optics_ui::Rect]) -> Vec<(i32, i32, i32, i32)> {
    rects
        .iter()
        .filter(|rect| rect.w > 0.0 && rect.h > 0.0)
        .map(|rect| {
            let x0 = rect.x.floor() as i32;
            let y0 = rect.y.floor() as i32;
            let x1 = (rect.x + rect.w).ceil() as i32;
            let y1 = (rect.y + rect.h).ceil() as i32;
            (x0, y0, x1 - x0, y1 - y0)
        })
        .collect()
}

/// The protocol's maximum; anything beyond is dropped, never sent to fail.
const MAX_MINIMIZE_TARGETS: usize = 256;

/// `set_minimize_targets` records: u64 window id, then x, y, width, height.
fn encode_minimize_targets(targets: &[(WindowId, tessera_primitives::Rect)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(targets.len().min(MAX_MINIMIZE_TARGETS) * 24);
    for (window, rect) in targets.iter().take(MAX_MINIMIZE_TARGETS) {
        bytes.extend(window.0.to_le_bytes());
        for value in [
            rect.origin.x,
            rect.origin.y,
            rect.size.w.max(0),
            rect.size.h.max(0),
        ] {
            bytes.extend(value.to_le_bytes());
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_input_region_rounds_outward_and_drops_empty_rects() {
        let rects = [
            optics_ui::Rect {
                x: 10.4,
                y: 0.6,
                w: 5.2,
                h: 1.0,
            },
            optics_ui::Rect {
                x: 3.0,
                y: 3.0,
                w: 0.0,
                h: 9.0,
            },
        ];
        assert_eq!(integral_region(&rects), vec![(10, 0, 6, 2)]);
    }

    #[test]
    fn minimize_targets_encode_as_fixed_records_within_the_protocol_bound() {
        let target = (WindowId(9), tessera_primitives::Rect::new(1, 2, 3, 4));
        let bytes = encode_minimize_targets(&[target]);
        assert_eq!(bytes.len(), 24);
        assert_eq!(&bytes[..8], &9u64.to_le_bytes());
        assert_eq!(&bytes[20..24], &4i32.to_le_bytes());
        let flood = vec![target; MAX_MINIMIZE_TARGETS + 10];
        assert_eq!(
            encode_minimize_targets(&flood).len(),
            MAX_MINIMIZE_TARGETS * 24
        );
    }
}
