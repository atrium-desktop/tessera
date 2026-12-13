//! The panel has one seat and one text-input-v3 object. Opt in only for
//! the topmost keyboard owner's editor and publish surface-logical geometry.
use tessera_primitives::input::TextInputState;
use tessera_shell::widgets::text_field::{Preedit, TextEdit};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
    ChangeCause, Event, ZwpTextInputV3,
};

use crate::app::App;

#[derive(Default)]
pub(crate) struct Session {
    focused: bool,
    serial: u32,
    sent: Option<TextInputState>,
    pending: TextEdit,
    wait_for_done: bool,
    ime_change: bool,
}

impl Session {
    fn reset(&mut self, focused: bool) {
        // The serial counts commits for the lifetime of the protocol object.
        *self = Self {
            focused,
            serial: self.serial,
            ..Self::default()
        };
    }

    fn done(&mut self, serial: u32) -> TextEdit {
        // A stale serial still applies locally. Defer feedback until the
        // compositor acknowledges the current commit (text-input-v3.done).
        self.wait_for_done = self.serial != serial;
        self.ime_change = true;
        std::mem::take(&mut self.pending)
    }

    fn sync(&mut self, input: &ZwpTextInputV3, state: Option<TextInputState>) {
        if !self.focused || (self.wait_for_done && state.is_some()) {
            return;
        }
        let ime_change = std::mem::take(&mut self.ime_change);
        if state == self.sent {
            return;
        }
        if let Some(next) = &state {
            if self.sent.is_none() {
                input.enable();
            }
            if let Some(text) = &next.surrounding_text
                && self.sent.as_ref().is_none_or(|last| {
                    last.surrounding_text != next.surrounding_text
                        || last.cursor != next.cursor
                        || last.anchor != next.anchor
                })
            {
                input.set_surrounding_text(text.clone(), next.cursor, next.anchor);
                if !ime_change {
                    input.set_text_change_cause(ChangeCause::Other);
                }
            }
            if let Some((x, y, w, h)) = next.cursor_rect
                && self.sent.as_ref().and_then(|s| s.cursor_rect) != next.cursor_rect
            {
                input.set_cursor_rectangle(x, y, w, h);
            }
        } else {
            input.disable();
            self.reset(true);
        }
        input.commit();
        self.serial = self.serial.wrapping_add(1);
        self.sent = state;
    }
}

impl App {
    pub(crate) fn sync_text_input(&mut self) {
        if self.ime.focused
            && let Some(input) = &self.text_input
        {
            self.ime.sync(input, self.shell.text_input_state());
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for App {
    fn event(
        app: &mut Self,
        _: &ZwpTextInputV3,
        event: Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let ime = &mut app.ime;
        match event {
            Event::Enter { .. } => {
                ime.reset(true);
                app.sync_text_input();
            }
            Event::Leave { .. } => {
                if ime.sent.is_some() {
                    app.shell.edit_text(TextEdit::default());
                    app.dirty = true;
                }
                ime.reset(false);
            }
            _ if ime.sent.is_none() => {}
            Event::CommitString { text } => ime.pending.commit = text,
            Event::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                ime.pending.preedit = text.map(|text| Preedit {
                    text,
                    begin: cursor_begin,
                    end: cursor_end,
                });
            }
            Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                ime.pending.delete_before = before_length;
                ime.pending.delete_after = after_length;
            }
            Event::Done { serial } => {
                app.shell.edit_text(ime.done(serial));
                app.dirty = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_done_applies_once_and_focus_loss_discards_partial_edits() {
        let mut session = Session {
            serial: 5,
            ..Default::default()
        };
        session.pending.commit = Some("测试".into());
        assert_eq!(session.done(4).commit.as_deref(), Some("测试"));
        assert!(session.wait_for_done);
        assert!(session.done(5).commit.is_none());
        assert!(!session.wait_for_done);
        session.pending.delete_before = 3;
        session.reset(false);
        session.reset(true);
        assert_eq!(session.serial, 5);
        assert_eq!(session.done(5).delete_before, 0);
    }
}
