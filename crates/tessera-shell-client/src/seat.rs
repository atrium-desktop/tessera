//! The panel's seat: pointer events inside its input region and keyboard
//! events while the compositor granted it exclusive keyboard focus.

use std::os::fd::AsFd;
use std::time::Instant;

use tessera_wl_client::AxisScroll;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{
        wl_keyboard::{self, KeyState, WlKeyboard},
        wl_pointer::{self, Axis, ButtonState, WlPointer},
        wl_seat::{self, Capability, WlSeat},
    },
};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{self, ZwpTextInputV3};

use crate::app::App;

impl Dispatch<WlSeat, ()> for App {
    fn event(
        app: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        else {
            return;
        };
        let has_pointer = capabilities.contains(Capability::Pointer);
        if has_pointer && app.wl_pointer.is_none() {
            let pointer = seat.get_pointer(qh, ());
            app.cursor_device = app
                .cursor_shapes
                .as_ref()
                .map(|manager| manager.get_pointer(&pointer, qh, ()));
            app.wl_pointer = Some(pointer);
        } else if !has_pointer && let Some(pointer) = app.wl_pointer.take() {
            if let Some(device) = app.cursor_device.take() {
                device.destroy();
            }
            pointer.release();
            app.pointer.left();
        }
        let has_keyboard = capabilities.contains(Capability::Keyboard);
        if has_keyboard && app.wl_keyboard.is_none() {
            app.wl_keyboard = Some(seat.get_keyboard(qh, ()));
        } else if !has_keyboard && let Some(keyboard) = app.wl_keyboard.take() {
            keyboard.release();
            app.keyboard.left();
        }
    }
}

impl Dispatch<WlPointer, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                app.pointer_serial = serial;
                app.forget_cursor();
                app.pointer.moved((surface_x, surface_y));
            }
            wl_pointer::Event::Leave { .. } => app.pointer.left(),
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => app.pointer.moved((surface_x, surface_y)),
            wl_pointer::Event::Button {
                serial,
                button,
                state: WEnum::Value(state),
                ..
            } => {
                app.pointer_serial = serial;
                app.pointer.button(button, state == ButtonState::Pressed);
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } => {
                let scroll = AxisScroll {
                    absolute: value,
                    discrete: 0,
                };
                match axis {
                    Axis::HorizontalScroll => app.pointer.axis(scroll, AxisScroll::default()),
                    Axis::VerticalScroll => app.pointer.axis(AxisScroll::default(), scroll),
                    _ => return,
                }
            }
            _ => return,
        }
        app.dirty = true;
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
            wl_keyboard::Event::Keymap { fd, size, .. } => {
                app.xkb.load_keymap(fd.as_fd(), size);
            }
            wl_keyboard::Event::Leave { .. } => {
                app.keyboard.left();
                app.xkb.reset_compose();
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                time,
                ..
            } => {
                let pressed = state == KeyState::Pressed;
                let repeatable = app.xkb.key_repeats(key);
                let event = if pressed {
                    let Some(event) = app.xkb.compose_key_press(key, time) else {
                        return;
                    };
                    event
                } else {
                    app.xkb.key_event(key, time)
                };
                if let Some(chrome_key) =
                    app.keyboard
                        .key(&event, pressed, repeatable, Instant::now())
                {
                    app.deliver_key(chrome_key);
                }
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
                app.keyboard.modifiers(mods_depressed);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                app.keyboard.repeat_info(rate, delay);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for App {
    fn event(
        app: &mut Self,
        _: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                app.text_input_focused = true;
                app.pending_ime_commit = None;
                app.sync_text_input();
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                app.text_input_focused = false;
                app.text_input_enabled = false;
                app.pending_ime_commit = None;
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                app.pending_ime_commit = text;
            }
            zwp_text_input_v3::Event::Done { .. } => {
                if let Some(text) = app.pending_ime_commit.take() {
                    app.deliver_text(&text);
                }
            }
            _ => {}
        }
    }
}
