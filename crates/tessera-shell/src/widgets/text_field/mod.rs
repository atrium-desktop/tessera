//! Single-line editing shared by chrome. Keyboard events, IME transactions
//! and pointer hit testing all use byte offsets into one committed string.
//! Composition is transient and never enters a query until committed.
mod view;

use std::ops::Range;
use tessera_primitives::input::{
    KeyChar, Mods, XKB_KEY_BackSpace, XKB_KEY_Escape, XKB_KEY_Left, XKB_KEY_Right,
};
use unicode_segmentation::UnicodeSegmentation;

// Keep the entire selection representable in one text-input-v3 context.
const MAX_BYTES: usize = 4000;

/// One double-buffered edit, applied atomically on text-input-v3.done.
#[derive(Default, Debug)]
pub struct TextEdit {
    pub delete_before: u32,
    pub delete_after: u32,
    pub commit: Option<String>,
    pub preedit: Option<Preedit>,
}

#[derive(Debug)]
pub struct Preedit {
    pub text: String,
    pub begin: i32,
    pub end: i32,
}

#[derive(Default)]
pub struct TextField {
    text: String,
    cursor: usize,
    anchor: usize,
    preedit: Option<Preedit>,
    scroll: f32,
    dragging: bool,
    caret: Option<(i32, i32, i32, i32)>,
}

impl TextField {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = 0;
        self.preedit = None;
        self.scroll = 0.0;
        self.dragging = false;
        self.caret = None;
    }

    pub fn take_text(&mut self) -> String {
        let taken = std::mem::take(&mut self.text);
        self.cursor = 0;
        self.anchor = 0;
        self.preedit = None;
        self.scroll = 0.0;
        self.dragging = false;
        self.caret = None;
        taken
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        let len = self.text.len();
        self.cursor = len;
        self.anchor = len;
        self.preedit = None;
        self.scroll = 0.0;
        self.dragging = false;
    }

    pub fn composing(&self) -> bool {
        self.preedit.is_some()
    }

    pub fn preedit_text(&self) -> Option<&str> {
        self.preedit
            .as_ref()
            .map(|p| p.text.as_str())
            .filter(|s| !s.is_empty())
    }

    pub fn cursor_byte(&self) -> usize {
        self.cursor
    }

    pub fn selection_range(&self) -> Range<usize> {
        self.selection()
    }

    pub fn set_cursor(&mut self, pos: usize, extend: bool) {
        let mut valid = pos.min(self.text.len());
        while valid > 0 && !self.text.is_char_boundary(valid) {
            valid -= 1;
        }
        self.preedit = None;
        self.move_to(valid, extend);
    }

    pub fn select_all(&mut self) {
        self.preedit = None;
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub fn clear_preedit(&mut self) {
        self.preedit = None;
    }

    pub fn set_caret_rect(&mut self, rect: Option<(i32, i32, i32, i32)>) {
        self.caret = rect;
    }

    fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    fn move_to(&mut self, pos: usize, extend: bool) {
        self.cursor = pos;
        if !extend {
            self.anchor = pos;
        }
    }

    fn replace(&mut self, range: Range<usize>, insert: &str) -> bool {
        if self.text.len() - range.len() + insert.len() > MAX_BYTES {
            return false;
        }
        let pos = range.start + insert.len();
        let changed = &self.text[range.clone()] != insert;
        self.text.replace_range(range, insert);
        self.move_to(pos, false);
        changed
    }

    fn previous(&self, word: bool) -> usize {
        let left = &self.text[..self.cursor];
        if word {
            left.trim_end()
                .trim_end_matches(|c: char| !c.is_whitespace())
                .len()
        } else {
            left.grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }

    fn next(&self, word: bool) -> usize {
        let right = &self.text[self.cursor..];
        if word {
            self.text.len()
                - right
                    .trim_start()
                    .trim_start_matches(|c: char| !c.is_whitespace())
                    .len()
        } else {
            self.cursor + right.graphemes(true).next().map_or(0, str::len)
        }
    }

    /// Returns whether committed text changed. Selection changes need a repaint
    /// but must preserve the selected search result.
    #[allow(non_upper_case_globals)]
    pub fn key(&mut self, key: &KeyChar) -> bool {
        const HOME: u32 = 0xff50;
        const END: u32 = 0xff57;
        const DELETE: u32 = 0xffff;
        if key.mods.has(Mods::ALT) || key.mods.has(Mods::SUPER) {
            return false;
        }
        if self.composing() {
            if key.keysym == XKB_KEY_Escape {
                self.preedit = None;
            }
            return false;
        }
        let ctrl = key.mods.has(Mods::CTRL);
        let extend = key.mods.has(Mods::SHIFT);
        let range = self.selection();
        match key.keysym {
            0x61 | 0x41 if ctrl => {
                self.anchor = 0;
                self.cursor = self.text.len();
            }
            0x75 | 0x55 if ctrl => return self.replace(0..self.text.len(), ""),
            HOME => self.move_to(0, extend),
            END => self.move_to(self.text.len(), extend),
            XKB_KEY_Left => self.move_to(
                if !extend && !range.is_empty() {
                    range.start
                } else {
                    self.previous(ctrl)
                },
                extend,
            ),
            XKB_KEY_Right => self.move_to(
                if !extend && !range.is_empty() {
                    range.end
                } else {
                    self.next(ctrl)
                },
                extend,
            ),
            XKB_KEY_BackSpace | DELETE | 0x77 | 0x57
                if ctrl || matches!(key.keysym, XKB_KEY_BackSpace | DELETE) =>
            {
                let delete = if !range.is_empty() {
                    range
                } else if key.keysym == DELETE {
                    self.cursor..self.next(ctrl)
                } else {
                    self.previous(ctrl)..self.cursor
                };
                return self.replace(delete, "");
            }
            _ if !ctrl => {
                if let Some(ch) = key.ch.filter(|c| !c.is_control()) {
                    return self.replace(range, ch.encode_utf8(&mut [0; 4]));
                }
            }
            _ => {}
        }
        false
    }

    /// Delete relative to the two ends of the selection before inserting
    /// committed text. A malformed byte range cannot split UTF-8 or cause
    /// a partial replacement.
    pub fn apply(&mut self, edit: TextEdit) -> bool {
        self.preedit = edit.preedit.filter(|p| {
            !p.text.is_empty() && p.text.len() <= MAX_BYTES && !p.text.contains(char::is_control)
        });
        let range = self.selection();
        let Some(start) = range.start.checked_sub(edit.delete_before as usize) else {
            return false;
        };
        let Some(end) = range.end.checked_add(edit.delete_after as usize) else {
            return false;
        };
        if !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
            return false;
        }
        if let Some(mut text) = edit.commit {
            text.retain(|c| !c.is_control());
            return self.replace(start..end, &text);
        }
        if start == range.start && end == range.end {
            return false;
        }
        self.text.replace_range(range.end..end, "");
        self.text.replace_range(start..range.start, "");
        self.cursor -= range.start - start;
        self.anchor -= range.start - start;
        true
    }

    pub fn context(&self) -> tessera_primitives::input::TextInputState {
        tessera_primitives::input::TextInputState {
            enabled: true,
            surrounding_text: Some(self.text.clone()),
            cursor: self.cursor as i32,
            anchor: self.anchor as i32,
            cursor_rect: self.caret,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(field: &mut TextField, keysym: u32, mods: Mods) -> bool {
        field.key(&KeyChar {
            keysym,
            ch: None,
            mods,
        })
    }

    fn commit(text: &str) -> TextEdit {
        TextEdit {
            commit: Some(text.into()),
            ..Default::default()
        }
    }

    #[test]
    fn grapheme_navigation_selection_and_replacement_preserve_utf8() {
        let mut f = TextField::default();
        f.apply(commit("中文👩‍💻e\u{301}"));
        assert!(!key(&mut f, XKB_KEY_Left, Mods::NONE));
        assert_eq!(f.cursor, "中文👩‍💻".len());
        key(&mut f, XKB_KEY_Left, Mods::SHIFT);
        assert_eq!(f.context().cursor, 6);
        assert_eq!(f.context().anchor, "中文👩‍💻".len() as i32);
        assert!(f.apply(commit("字")));
        assert_eq!(f.text(), "中文字e\u{301}");
        key(&mut f, 0xffff, Mods::NONE);
        assert_eq!(f.text(), "中文字");
        key(&mut f, 0xff50, Mods::NONE);
        assert!(!key(&mut f, XKB_KEY_BackSpace, Mods::NONE));
        key(&mut f, 0xff57, Mods::SHIFT);
        f.apply(commit("abc"));
        assert_eq!(f.text(), "abc");
    }

    #[test]
    fn ime_delete_excludes_selection_and_commit_replaces_it() {
        let mut f = TextField::default();
        f.apply(commit("abc文def"));
        f.move_to(3, false);
        f.move_to(6, true);
        assert!(!f.apply(TextEdit {
            delete_before: 4,
            ..commit("x")
        }));
        assert_eq!(f.text(), "abc文def");
        assert!(f.apply(TextEdit {
            delete_before: 1,
            delete_after: 1,
            ..Default::default()
        }));
        assert_eq!(&f.text()[f.selection()], "文");
        f.apply(TextEdit {
            delete_before: 1,
            delete_after: 1,
            ..commit("字")
        });
        assert_eq!(f.text(), "a字f");
        assert_eq!(f.cursor, 4);
        assert!(!f.apply(TextEdit {
            delete_before: 1,
            ..commit("y")
        }));
        assert_eq!(f.text(), "a字f");
    }

    #[test]
    fn oversized_commit_cannot_corrupt_a_multibyte_boundary() {
        let mut f = TextField::default();
        f.apply(commit(&"a".repeat(MAX_BYTES - 1)));
        assert!(!f.apply(commit("中")));
        assert_eq!(f.text().len(), MAX_BYTES - 1);
        f.apply(commit("\0\nx"));
        assert_eq!(f.context().cursor, MAX_BYTES as i32);
    }
}
