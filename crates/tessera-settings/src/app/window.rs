//! Shell, surface configuration and monitor scale events.
use super::*;

type Size = (u32, u32);

/// A toplevel size becomes usable only on xdg_surface.configure. Scale events
/// are independent and may arrive before the first configure.
pub(super) struct Geometry {
    size: Size,
    proposed: Option<Size>,
    scale_120: u32,
    configured: bool,
    applied: Option<(Size, u32)>,
}

impl Geometry {
    pub(super) fn new(size: Size) -> Self {
        Self {
            size,
            proposed: None,
            scale_120: 120,
            configured: false,
            applied: None,
        }
    }

    fn propose(&mut self, width: i32, height: i32) {
        let dimension = |value: i32, current, min| {
            if value > 0 {
                (value as u32).max(min)
            } else {
                current
            }
        };
        self.proposed = Some((
            dimension(width, self.size.0, MIN_SIZE.0),
            dimension(height, self.size.1, MIN_SIZE.1),
        ));
    }

    fn acknowledge(&mut self) {
        self.configured = true;
        if let Some(size) = self.proposed.take() {
            self.size = size;
        }
    }

    pub(super) fn take_change(&mut self) -> Option<(Size, u32)> {
        let next = (self.size, self.scale_120);
        if !self.configured || self.applied == Some(next) {
            return None;
        }
        self.applied = Some(next);
        Some(next)
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(App: ignore WlCompositor);

impl Dispatch<WlSurface, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && app.viewport.is_none()
        {
            app.geometry.scale_120 = (factor.max(1) as u32).saturating_mul(120);
        }
    }
}

wayland_client::delegate_noop!(App: ignore WlOutput);

impl Dispatch<XdgWmBase, ()> for App {
    fn event(
        _: &mut Self,
        wm: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for App {
    fn event(
        app: &mut Self,
        xdg_surface: &XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            app.geometry.acknowledge();
        }
    }
}

impl Dispatch<XdgToplevel, ()> for App {
    fn event(
        app: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                app.geometry.propose(width, height);
            }
            xdg_toplevel::Event::Close => {
                app.exit = true;
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(App: ignore ZxdgDecorationManagerV1);

wayland_client::delegate_noop!(App: ignore ZxdgToplevelDecorationV1);

wayland_client::delegate_noop!(App: ignore WpCursorShapeManagerV1);

wayland_client::delegate_noop!(App: ignore WpCursorShapeDeviceV1);

wayland_client::delegate_noop!(App: ignore WpViewporter);

wayland_client::delegate_noop!(App: ignore WpViewport);

wayland_client::delegate_noop!(App: ignore WpFractionalScaleManagerV1);

impl Dispatch<WpFractionalScaleV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.geometry.scale_120 = scale.max(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_configures_and_scale_without_applying_unacknowledged_sizes() {
        let mut window = Geometry::new(DEFAULT_SIZE);
        window.scale_120 = 150;
        window.propose(600, 0);
        assert_eq!(window.take_change(), None);
        window.acknowledge();
        window.propose(920, 690);
        window.acknowledge();
        window.propose(540, 360);
        assert_eq!(window.take_change(), Some(((920, 690), 150)));
        assert_eq!(window.take_change(), None);
        window.acknowledge();
        window.propose(920, 690);
        window.acknowledge();
        assert_eq!(window.take_change(), None);
        window.scale_120 = 180;
        assert_eq!(window.take_change(), Some(((920, 690), 180)));
        window.propose(1, 0);
        window.acknowledge();
        assert_eq!(window.take_change(), Some(((MIN_SIZE.0, 690), 180)));
    }
}
