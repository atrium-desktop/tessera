//! Optics hosts the field as an application-owned editing surface. The same
//! measured prefix determines the visible caret and the IME anchor.
use super::*;
use crate::widgets::geom::contains;
use optics_ui::{Align, Color, Frame, Insets, LabelOpts, LayoutOpts, Rect};
use tessera_design::{Design, materials::chrome_place};

fn hit(text: &str, x: f32, width: impl Fn(&str) -> f32) -> usize {
    let stops: Vec<_> = text
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let right = stops.partition_point(|&i| width(&text[..i]) < x);
    if right == 0 {
        return 0;
    }
    if right == stops.len() {
        return text.len();
    }
    let (a, b) = (stops[right - 1], stops[right]);
    if x - width(&text[..a]) < width(&text[..b]) - x {
        a
    } else {
        b
    }
}

fn block(frame: &mut Frame, id: &str, rect: Rect, color: Color) {
    if rect.w > 0.0 {
        frame.place(
            id,
            &chrome_place(
                rect,
                LayoutOpts {
                    bg: color,
                    padding: Insets::ZERO,
                    ..Default::default()
                },
            ),
            |_| {},
        );
    }
}

impl TextField {
    pub fn show(
        &mut self,
        frame: &mut Frame,
        rect: Rect,
        placeholder: &str,
        design: &Design,
        size: f32,
        focused: bool,
        pointer: (f32, f32),
        pressed: bool,
        down: bool,
    ) {
        if rect.w <= 0.0 {
            self.caret = None;
            return;
        }
        let width = |text: &str| frame.measure_text(text, size).width;
        if pressed {
            self.dragging = focused && contains(rect, pointer.0, pointer.1);
        }
        if self.dragging && (pressed || down) {
            self.preedit = None;
            let at = hit(&self.text, pointer.0 - rect.x + self.scroll, width);
            self.move_to(at, !pressed);
        }
        self.dragging &= down;

        let selection = self.selection();
        let mut shown = self.text.clone();
        let mut cursor = self.cursor;
        let mut highlight = selection.clone();
        let mut visible = true;
        let mut underline = None;
        if let Some(p) = &self.preedit {
            shown.replace_range(selection.clone(), &p.text);
            let offset = |idx: i32| {
                let byte = usize::try_from(idx)
                    .ok()
                    .filter(|&i| p.text.is_char_boundary(i))
                    .unwrap_or(p.text.len());
                selection.start + byte
            };
            visible = p.begin >= 0;
            cursor = offset(p.begin);
            let end = offset(p.end);
            highlight = cursor.min(end)..cursor.max(end);
            underline = Some(selection.start..selection.start + p.text.len());
        }
        let prefix = |i| width(&shown[..i]);
        let caret_x = prefix(cursor);
        let available = (rect.w - 2.0).max(0.0);
        let total = width(&shown);
        self.scroll = self
            .scroll
            .min((total - available).max(0.0))
            .max(caret_x - available)
            .min(caret_x);
        let x = rect.x - self.scroll;
        let height = (size * 1.25).min(rect.h);
        let line = Rect {
            x,
            y: rect.y + (rect.h - height) / 2.0,
            w: total,
            h: height,
        };
        let span = |range: Range<usize>| {
            let start = prefix(range.start);
            Rect {
                x: x + start,
                w: prefix(range.end) - start,
                ..line
            }
        };
        let selected = span(highlight);
        let clause = underline.map(span);
        let caret = Rect {
            x: x + caret_x,
            w: 2.0,
            ..line
        };
        let label = if shown.is_empty() {
            placeholder
        } else {
            &shown
        };
        let label_rect = Rect {
            x,
            w: width(label).ceil().max(rect.w) + 2.0,
            ..rect
        };
        frame.clip_begin(rect);
        block(
            frame,
            "field-selection",
            selected,
            design.colors.launcher_selection_surface,
        );
        frame.place(
            "field-text",
            &chrome_place(
                label_rect,
                LayoutOpts {
                    padding: Insets::ZERO,
                    cross: Align::Center,
                    ..Default::default()
                },
            ),
            |f| {
                f.row()
                    .with_opts(&LayoutOpts {
                        height: rect.h,
                        width: label_rect.w,
                        cross: Align::Center,
                        padding: Insets::ZERO,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.label_with(
                            label,
                            &LabelOpts {
                                size,
                                ..Default::default()
                            },
                        )
                    });
            },
        );
        if let Some(clause) = clause {
            block(
                frame,
                "field-preedit",
                Rect {
                    y: line.y + height,
                    h: 1.0,
                    ..clause
                },
                design.colors.application_accent,
            );
        }
        if focused {
            if visible {
                block(frame, "field-caret", caret, design.colors.application_text);
            }
            frame.set_caret_rect(caret);
            frame.set_text_context(&self.text, self.cursor as u32, false);
            self.caret = Some((
                caret.x.round() as i32,
                caret.y.round() as i32,
                2,
                height.ceil() as i32,
            ));
        }
        frame.clip_end();
    }
}

#[test]
fn hit_chooses_nearest_grapheme_even_inside_a_multibyte_string() {
    let width = |s: &str| s.graphemes(true).count() as f32 * 10.0;
    let text = "a👩‍💻文";
    assert_eq!(hit(text, -1.0, width), 0);
    assert_eq!(hit(text, 14.0, width), 1);
    assert_eq!(hit(text, 16.0, width), "a👩‍💻".len());
    assert_eq!(hit(text, 99.0, width), text.len());
}
