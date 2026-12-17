//! Wayland keyboard and pointer events, shortcuts and cursor feedback.
use super::*;

impl App {
    fn clear_pointer_focus(&mut self) {
        self.pointer_on_surface = false;
        self.finger_scroll = false;
        self.pointer_axis = Default::default();
        self.input.pointer_left();
        if let Some(studio) = self.surface.as_mut().and_then(|s| s.panels.studio.as_mut()) {
            studio.finish_pinch(&self.host, true);
        }
        self.frames.discrete_input();
    }

    fn flush_axis(&mut self) {
        let (h, v) = std::mem::take(&mut self.pointer_axis);
        // axis_source applies only to this wl_pointer.frame. A stop-only
        // frame has no displacement but must still consume its source.
        let finger = std::mem::take(&mut self.finger_scroll);
        if !self.pointer_on_surface || (h == AxisScroll::default() && v == AxisScroll::default()) {
            return;
        }
        if finger
            && self
                .surface
                .as_mut()
                .and_then(|s| s.panels.studio.as_mut())
                .is_some_and(|studio| {
                    studio.pan(
                        &self.host,
                        self.pointer_pos,
                        -h.absolute as f32,
                        -v.absolute as f32,
                    )
                })
        {
            self.frames.animating = true;
        } else {
            self.input.axis(h, v);
        }
        self.frames.continuous_input();
    }

    pub(super) fn set_cursor(&mut self, shape: Shape) {
        if self.cursor_shape == Some(shape) {
            return;
        }
        if let Some(device) = &self.cursor_device {
            device.set_shape(self.last_pointer_serial, shape);
            self.cursor_shape = Some(shape);
        }
    }

    fn handle_key(&mut self, event: KeyEvent, pressed: bool, repeat: bool) {
        if pressed && self.input.ctrl() {
            match event.keysym {
                Keysym::f => {
                    self.host.focus_search();
                    self.frames.discrete_input();
                    return;
                }
                Keysym::q | Keysym::w => {
                    self.exit = true;
                    return;
                }
                _ => {}
            }
        }
        if pressed && event.keysym == Keysym::Escape && self.host.escape() {
            self.frames.discrete_input();
            return;
        }
        self.input.key(&event, pressed, repeat);
        self.frames.discrete_input();
    }
}

pub(super) fn cursor_shape(hint: optics_ui::CursorHint) -> Shape {
    match hint {
        optics_ui::CursorHint::Default | optics_ui::CursorHint::Pointer => Shape::Default,
        optics_ui::CursorHint::Text => Shape::Text,
        optics_ui::CursorHint::ResizeNs => Shape::NsResize,
        optics_ui::CursorHint::ResizeEw => Shape::EwResize,
        optics_ui::CursorHint::Grab => Shape::Grab,
        optics_ui::CursorHint::Grabbing => Shape::Grabbing,
    }
}

impl Dispatch<WlSeat, ()> for App {
    fn event(
        app: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if app.data_device.is_none()
                && let Some(mgr) = &app.data_device_manager
            {
                app.data_device = Some(mgr.get_data_device(seat, qh, ()));
            }
            if caps.contains(Capability::Keyboard) && app.keyboard.is_none() {
                app.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if caps.contains(Capability::Pointer) && app.pointer.is_none() {
                let pointer = seat.get_pointer(qh, ());
                app.cursor_device = app
                    .cursor_shapes
                    .as_ref()
                    .map(|mgr| mgr.get_pointer(&pointer, qh, ()));
                app.pinch = app
                    .gestures
                    .as_ref()
                    .map(|mgr| mgr.get_pinch_gesture(&pointer, qh, ()));
                app.pointer = Some(pointer);
            } else if !caps.contains(Capability::Pointer)
                && let Some(pointer) = app.pointer.take()
            {
                app.clear_pointer_focus();
                if let Some(pinch) = app.pinch.take() {
                    pinch.destroy();
                }
                if let Some(cursor) = app.cursor_device.take() {
                    cursor.destroy();
                }
                if pointer.version() >= 3 {
                    pointer.release();
                }
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                use std::os::fd::AsFd;
                app.xkb.load_keymap(fd.as_fd(), size);
            }
            wl_keyboard::Event::Enter { serial, .. } => {
                app.input_serial = serial;
                app.frames.discrete_input();
            }
            wl_keyboard::Event::Leave { .. } => {
                app.input.modifiers(Modifiers::default());
                app.frames.discrete_input();
            }
            wl_keyboard::Event::Key {
                time,
                key,
                state: WEnum::Value(state),
                ..
            } => {
                let pressed = state == KeyState::Pressed;
                let ev = app.xkb.key_event(key, time);
                app.handle_key(ev, pressed, false);
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                app.xkb
                    .update_modifiers(mods_depressed, mods_latched, mods_locked, group);
                app.input.modifiers(app.xkb.modifiers);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for App {
    fn event(
        app: &mut Self,
        pointer: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if app.pointer.as_ref() != Some(pointer) {
            return;
        }
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                if surface == app.wl_surface {
                    app.pointer_on_surface = true;
                    app.last_pointer_serial = serial;
                    app.cursor_shape = None;
                    app.pointer_pos = (surface_x, surface_y);
                    app.input.pointer_moved(app.pointer_pos);
                    app.frames.discrete_input();
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if surface == app.wl_surface {
                    app.clear_pointer_focus();
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if app.pointer_on_surface {
                    app.pointer_pos = (surface_x, surface_y);
                    app.input.pointer_moved(app.pointer_pos);
                    app.frames.continuous_input();
                }
            }
            wl_pointer::Event::Button {
                serial,
                button,
                state: WEnum::Value(state),
                ..
            } => {
                if app.pointer_on_surface {
                    app.last_pointer_serial = serial;
                    let pressed = state == ButtonState::Pressed;
                    if pressed {
                        app.input_serial = serial;
                        app.input.pointer_moved(app.pointer_pos);
                    }
                    app.input.button(button, pressed);
                    app.frames.discrete_input();
                }
            }
            wl_pointer::Event::AxisSource { axis_source, .. } => {
                app.finger_scroll =
                    matches!(axis_source, WEnum::Value(wl_pointer::AxisSource::Finger));
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } => {
                if app.pointer_on_surface {
                    match axis {
                        Axis::HorizontalScroll => app.pointer_axis.0.absolute += value,
                        Axis::VerticalScroll => app.pointer_axis.1.absolute += value,
                        _ => {}
                    }
                    // wl_pointer.frame was introduced in version 5.
                    if pointer.version() < 5 {
                        app.flush_axis();
                    }
                }
            }
            wl_pointer::Event::AxisDiscrete {
                axis: WEnum::Value(axis),
                discrete,
            } => {
                if app.pointer_on_surface {
                    match axis {
                        Axis::HorizontalScroll => app.pointer_axis.0.discrete += discrete,
                        Axis::VerticalScroll => app.pointer_axis.1.discrete += discrete,
                        _ => {}
                    }
                }
            }
            wl_pointer::Event::Frame => app.flush_axis(),
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(App: ignore ZwpPointerGesturesV1);

impl Dispatch<ZwpPointerGesturePinchV1, ()> for App {
    fn event(
        app: &mut Self,
        pinch: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_pointer_gesture_pinch_v1::Event;
        if app.pinch.as_ref() != Some(pinch) {
            return;
        }
        let Some(studio) = app.surface.as_mut().and_then(|s| s.panels.studio.as_mut()) else {
            return;
        };
        match event {
            Event::Begin {
                surface, fingers, ..
            } if surface == app.wl_surface && app.pointer_on_surface => {
                studio.begin_pinch(&app.host, app.pointer_pos, fingers)
            }
            Event::Update { scale, .. } => {
                app.frames.animating |= studio.pinch(&app.host, scale as f32);
            }
            Event::End { cancelled, .. } => {
                app.frames.animating |= studio.finish_pinch(&app.host, cancelled != 0);
            }
            _ => {}
        }
    }
}
