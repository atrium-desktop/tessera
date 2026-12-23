//! The current detail page owns the scan affordance. Discovery itself is
//! owned by the service, including scans initiated outside this sheet.
use super::*;
use optics_ui::{IconId, IconPath, VectorIcon};
use tessera_desktop::system::{BluetoothLinkState, CastDiscovery, WifiLinkState};

const FRAMES: usize = 48;
const PERIOD: f32 = 1.2;

pub(super) struct ScanButton {
    pub id: &'static str,
    pub enabled: bool,
    pub scanning: bool,
    pub icon: IconId,
}

// Optics draws registered paths without a rotation transform. Cache at most
// one turn on this sheet's UI context, populating only frames actually used.
pub(super) struct ScanIndicator {
    phase: f32,
    icons: [Option<IconId>; FRAMES],
}

impl Default for ScanIndicator {
    fn default() -> Self {
        Self {
            phase: 0.0,
            icons: [None; FRAMES],
        }
    }
}

impl ControlCenter {
    fn scanning(&self) -> bool {
        match self.page {
            Page::Wifi => self.status.wifi_state == WifiLinkState::Scanning,
            Page::Bluetooth => self.status.bluetooth_state == BluetoothLinkState::Scanning,
            Page::Cast => self.status.cast.discovery == CastDiscovery::Scanning,
            _ => false,
        }
    }

    pub(super) fn scan_animating(&self) -> bool {
        self.open && self.surface == Sheet::Controls && !self.reduced_motion && self.scanning()
    }

    pub(super) fn advance_scan(&mut self, dt: f32) {
        self.scan.phase = if self.scan_animating() {
            (self.scan.phase + dt / PERIOD).fract()
        } else {
            0.0
        };
    }

    pub(super) fn scan_button(
        &mut self,
        f: &mut Frame,
        id: &'static str,
        enabled: bool,
    ) -> ScanButton {
        let index = if self.scan_animating() {
            (self.scan.phase * FRAMES as f32) as usize
        } else {
            0
        };
        let icon = *self.scan.icons[index].get_or_insert_with(|| {
            f.register_icon(&arrow(index))
                .unwrap_or_else(|| tessera_design::icons::Glyph::RotateCw.id())
        });
        ScanButton {
            id,
            enabled,
            scanning: self.scanning(),
            icon,
        }
    }
}

// A 324° circular arc and an optically balanced arrowhead in the standard
// 24-unit view box (2 px stroke, rounded ends via endcap discs). Radius 7.8
// and a 4.1-unit chevron keep every rotated frame (including stroke caps)
// inside [0.3, 23.7], centered on (12, 12) with a tight 36° gap on the right.
fn arrow(index: usize) -> VectorIcon {
    const CENTER: f32 = 12.0;
    const RADIUS: f32 = 7.8;
    const SWEEP_DEG: f32 = 324.0;
    const SEGMENTS: usize = 4;
    const START_DEG: f32 = 18.0; // ~3:36 o'clock; sweeps clockwise to ~2:24 o'clock.
    const WING_LEN: f32 = 4.1;
    // Slight inward bias compensates for the arc's curvature so the outer wing
    // hugs the circle silhouette while the inner wing stays open and crisp.
    const OUTER_WING_DEG: f32 = 35.0;
    const INNER_WING_DEG: f32 = 52.0;

    let base_rot = std::f32::consts::TAU * index as f32 / FRAMES as f32;
    let start_rad = START_DEG.to_radians() + base_rot;
    let step = (SWEEP_DEG / SEGMENTS as f32).to_radians();
    // Exact cubic Bezier handle length for a circular arc of angle `step`.
    let handle = (4.0 / 3.0) * (step * 0.25).tan() * RADIUS;

    let at = |theta: f32| {
        let (sin, cos) = theta.sin_cos();
        (CENTER + RADIUS * cos, CENTER + RADIUS * sin)
    };
    let tangent = |theta: f32| {
        let (sin, cos) = theta.sin_cos();
        (-sin, cos)
    };

    let (sx, sy) = at(start_rad);
    let mut path = IconPath::new().move_to(sx, sy);
    let mut caps = IconPath::new().circle(sx, sy, 1.0);

    for seg in 0..SEGMENTS {
        let a0 = start_rad + step * seg as f32;
        let a1 = a0 + step;
        let (x0, y0) = at(a0);
        let (tx0, ty0) = tangent(a0);
        let (x1, y1) = at(a1);
        let (tx1, ty1) = tangent(a1);
        path = path.cubic_to(
            x0 + handle * tx0,
            y0 + handle * ty0,
            x1 - handle * tx1,
            y1 - handle * ty1,
            x1,
            y1,
        );
    }

    let end_rad = start_rad + SWEEP_DEG.to_radians();
    let (tip_x, tip_y) = at(end_rad);
    caps = caps.circle(tip_x, tip_y, 1.0);

    // Back-tangent points opposite the clockwise travel direction at `end_rad`.
    // In y-down coordinates, +delta rotates outward (away from center) and
    // -delta rotates inward (toward center).
    let (tx, ty) = tangent(end_rad);
    let back_angle = (-ty).atan2(-tx);
    for delta in [OUTER_WING_DEG.to_radians(), -INNER_WING_DEG.to_radians()] {
        let (sin, cos) = (back_angle + delta).sin_cos();
        let wx = tip_x + WING_LEN * cos;
        let wy = tip_y + WING_LEN * sin;
        path = path.move_to(tip_x, tip_y).line_to(wx, wy);
        caps = caps.circle(wx, wy, 1.0);
    }

    VectorIcon::new().stroke(path).fill(caps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_motion_follows_visible_service_and_reuses_one_turn() {
        let mut panel = ControlCenter::without_sources();
        panel.open = true;
        panel.surface = Sheet::Controls;
        panel.page = Page::Wifi;
        assert!(!panel.scan_animating());
        panel.status.wifi_state = WifiLinkState::Scanning;
        let mut ui = optics_ui::Ui::headless().unwrap();
        let input = Input::new((120.0, 120.0), 0.016);
        let mut frame = |panel: &mut ControlCenter| {
            ui.frame(&input, |f| {
                let scan = panel.scan_button(f, "test-scan", true);
                assert!(scan.scanning);
                assert!(!scan.icon.is_none());
                scan.icon
            })
        };
        let rest = frame(&mut panel);
        for i in 1..FRAMES {
            panel.advance_scan(PERIOD * (1.0 / FRAMES as f32));
            assert_ne!(frame(&mut panel), rest, "frame {i}");
        }
        panel.reduced_motion = true;
        assert!(!panel.scan_animating());
        assert_eq!(frame(&mut panel), rest);
        panel.reduced_motion = false;
        panel.page = Page::Bluetooth;
        assert!(!panel.scan_animating());
        panel.status.bluetooth_state = BluetoothLinkState::Scanning;
        assert!(panel.scan_animating());
        panel.page = Page::Cast;
        assert!(!panel.scan_animating());
        panel.status.cast.discovery = CastDiscovery::Scanning;
        assert!(panel.scan_animating());
        panel.open = false;
        assert!(!panel.scan_animating());
        panel.advance_scan(0.1);
        assert_eq!(panel.scan.phase, 0.0);
    }

    #[test]
    fn scan_arrow_frames_all_register_within_viewbox() {
        let mut ui = optics_ui::Ui::headless().unwrap();
        let input = Input::new((64.0, 64.0), 0.016);
        ui.frame(&input, |f| {
            for index in 0..FRAMES {
                let id = f.register_icon(&arrow(index));
                assert!(id.is_some(), "frame {index} failed to register");
            }
        });
    }
}
