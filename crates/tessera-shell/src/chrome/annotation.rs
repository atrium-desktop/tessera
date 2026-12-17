//! Interactive full-output screen annotation glass (`ChromeLayer::Annotation`,
//! ADR-0316).
//!
//! Three-state lifecycle:
//! - [`AnnotationMode::Destroyed`]: dormant; zero composition, zero input capture,
//!   hardware plane bypasses unaffected.
//! - [`AnnotationMode::Editing`]: intercepts pointer and keyboard input over the
//!   output to draw vector strokes (pen, highlighter, arrow, rectangle) and place
//!   inline text notes (with full Wayland IME / CJK support via [`TextField`]),
//!   with a floating minimalist toolbar at the bottom edge.
//! - [`AnnotationMode::Pinned`]: exits editing while keeping every stroke and
//!   text note visible on the glass; toolbar hides and all pointer/keyboard input
//!   passes strictly through to underlying windows (`click-through`).
//!
//! Clearing the canvas (`AnnotationAction::Clear`) removes all strokes and text
//! notes while keeping the canvas alive in its current active mode (and is
//! undoable); only `AnnotationAction::Destroy` tears down the canvas and returns
//! to [`AnnotationMode::Destroyed`].

use optics_ui::{
    Align, Color, CornerRadii, Frame, Input, Insets, LayoutOpts, Rect as UiRect, Style, TextSpan,
};
use tessera_design::{Design, materials};
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_i18n::Localizer;
use tessera_primitives::input::{KeyChar, Mods, TextInputState, XKB_KEY_Escape, XKB_KEY_Return};
use tessera_primitives::{Point, Rect, Size};

use crate::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeLayer, ChromeUpdate, CursorShape,
};
use crate::widgets::text_field::{TextEdit, TextField};

const TOOLBAR_HEIGHT: f32 = 44.0;
const TOOLBAR_BOTTOM_MARGIN: f32 = 24.0;
const TOOLBAR_PAD_X: f32 = 14.0;
const TOOLBAR_GAP: f32 = 6.0;
const SWATCH_SIZE: f32 = 18.0;
const SWATCH_GAP: f32 = 8.0;
const MIN_POINT_DISTANCE_SQ: f32 = 4.0; // 2.0 logical px decimation

/// High-contrast presentation color palette (RGBA).
const PALETTE: [[u8; 4]; 5] = [
    [245, 250, 255, 255], // Cool White
    [255, 77, 94, 255],   // Signal Red
    [255, 184, 48, 255],  // Amber
    [52, 211, 153, 255],  // Mint
    [56, 189, 248, 255],  // Sky
];

/// Lifecycle state of the screen annotation glass (ADR-0316).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnnotationMode {
    /// Canvas does not exist; zero rendering, zero input capture.
    #[default]
    Destroyed,
    /// Canvas is active and intercepts pointer/keyboard for drawing and text.
    Editing,
    /// Canvas stays visible on top while all input passes through underneath.
    Pinned,
}

/// Active drawing/annotation tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnnotationTool {
    #[default]
    Pen,
    Highlighter,
    Arrow,
    Rect,
    Text,
}

impl AnnotationTool {
    const ALL: [Self; 5] = [
        Self::Pen,
        Self::Highlighter,
        Self::Arrow,
        Self::Rect,
        Self::Text,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Highlighter => "Mark",
            Self::Arrow => "Arrow",
            Self::Rect => "Rect",
            Self::Text => "Text",
        }
    }

    const fn stroke_width(self) -> f32 {
        match self {
            Self::Pen => 3.0,
            Self::Highlighter => 16.0,
            Self::Arrow => 3.0,
            Self::Rect => 2.5,
            Self::Text => 0.0,
        }
    }
}

/// Discrete lifecycle commands dispatched to [`ScreenAnnotation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationAction {
    /// `Destroyed -> Editing`, `Editing -> Pinned`, `Pinned -> Editing`.
    Toggle,
    /// Clear all strokes and text notes without destroying the canvas.
    Clear,
    /// Destroy the canvas and return to [`AnnotationMode::Destroyed`].
    Destroy,
}

/// One vector stroke or geometric shape in logical output coordinates.
/// Rendered natively on the compositor's Primary canvas via `optics-gfx`.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationStroke {
    pub tool: AnnotationTool,
    pub color: [u8; 4],
    pub width: f32,
    pub points: Vec<(f32, f32)>,
}

impl AnnotationStroke {
    /// Conservative logical bounding rectangle covering the stroke, its width,
    /// anti-aliasing fringe, and any arrowhead wings.
    #[must_use]
    pub fn logical_bounds(&self) -> Option<Rect> {
        let &(first_x, first_y) = self.points.first()?;
        let mut min_x = first_x;
        let mut min_y = first_y;
        let mut max_x = first_x;
        let mut max_y = first_y;
        for &(x, y) in &self.points[1..] {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let extra = match self.tool {
            AnnotationTool::Arrow => self.width + 24.0,
            _ => self.width * 0.5 + 4.0,
        };
        let x0 = (min_x - extra).floor() as i32;
        let y0 = (min_y - extra).floor() as i32;
        let x1 = (max_x + extra).ceil() as i32;
        let y1 = (max_y + extra).ceil() as i32;
        Some(Rect {
            origin: Point { x: x0, y: y0 },
            size: Size {
                w: (x1 - x0).max(1),
                h: (y1 - y0).max(1),
            },
        })
    }
}

/// One committed text note in logical output coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationText {
    pub position: (f32, f32),
    pub color: [u8; 4],
    pub text: String,
}

struct ActiveTextDraft {
    position: (f32, f32),
    color: [u8; 4],
    field: TextField,
}

#[derive(Debug, Clone)]
enum UndoEntry {
    Stroke,
    Text,
    Clear {
        strokes: Vec<AnnotationStroke>,
        texts: Vec<AnnotationText>,
    },
}

/// Compositor-owned screen annotation glass (`ChromeLayer::Annotation`).
pub struct ScreenAnnotation {
    mode: AnnotationMode,
    tool: AnnotationTool,
    color_index: usize,
    strokes: Vec<AnnotationStroke>,
    active_stroke: Option<AnnotationStroke>,
    texts: Vec<AnnotationText>,
    active_text: Option<ActiveTextDraft>,
    undo_stack: Vec<UndoEntry>,
    redo_strokes: Vec<AnnotationStroke>,
    redo_texts: Vec<AnnotationText>,
    prev_mouse_down: bool,
    toolbar_rect: UiRect,
    design: Design,
    stroke_revision: u64,
}

impl Default for ScreenAnnotation {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenAnnotation {
    #[must_use]
    pub fn new() -> Self {
        Self {
            mode: AnnotationMode::Destroyed,
            tool: AnnotationTool::Pen,
            color_index: 0,
            strokes: Vec::new(),
            active_stroke: None,
            texts: Vec::new(),
            active_text: None,
            undo_stack: Vec::new(),
            redo_strokes: Vec::new(),
            redo_texts: Vec::new(),
            prev_mouse_down: false,
            toolbar_rect: UiRect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            design: Design::dark(),
            stroke_revision: 0,
        }
    }

    pub fn mode(&self) -> AnnotationMode {
        self.mode
    }

    pub fn stroke_revision(&self) -> u64 {
        self.stroke_revision
    }

    /// Snapshot of all committed strokes plus any in-progress stroke for
    /// compositor vector rendering.
    pub fn visible_strokes(&self) -> Vec<AnnotationStroke> {
        if self.mode == AnnotationMode::Destroyed {
            return Vec::new();
        }
        let mut out = self.strokes.clone();
        if let Some(live) = &self.active_stroke {
            out.push(live.clone());
        }
        out
    }

    fn bump_strokes(&mut self) {
        self.stroke_revision = self.stroke_revision.wrapping_add(1);
    }

    fn current_color(&self) -> [u8; 4] {
        let mut rgba = PALETTE[self.color_index % PALETTE.len()];
        if self.tool == AnnotationTool::Highlighter {
            rgba[3] = 104;
        }
        rgba
    }

    fn commit_active_text(&mut self) {
        if let Some(draft) = self.active_text.take() {
            let trimmed = draft.field.text().trim();
            if !trimmed.is_empty() {
                self.texts.push(AnnotationText {
                    position: draft.position,
                    color: draft.color,
                    text: draft.field.text().to_owned(),
                });
                self.undo_stack.push(UndoEntry::Text);
                self.redo_strokes.clear();
                self.redo_texts.clear();
            }
        }
    }

    fn finish_active_stroke(&mut self) {
        if let Some(stroke) = self.active_stroke.take()
            && !stroke.points.is_empty()
        {
            self.strokes.push(stroke);
            self.undo_stack.push(UndoEntry::Stroke);
            self.redo_strokes.clear();
            self.redo_texts.clear();
            self.bump_strokes();
        }
    }

    fn clear_canvas(&mut self) {
        self.commit_active_text();
        self.finish_active_stroke();
        if self.strokes.is_empty() && self.texts.is_empty() {
            return;
        }
        let had_strokes = !self.strokes.is_empty();
        let prev_strokes = std::mem::take(&mut self.strokes);
        let prev_texts = std::mem::take(&mut self.texts);
        self.undo_stack.push(UndoEntry::Clear {
            strokes: prev_strokes,
            texts: prev_texts,
        });
        self.redo_strokes.clear();
        self.redo_texts.clear();
        if had_strokes {
            self.bump_strokes();
        }
    }

    fn destroy_canvas(&mut self) {
        if self.mode == AnnotationMode::Destroyed {
            return;
        }
        let had_strokes = !self.strokes.is_empty() || self.active_stroke.is_some();
        self.mode = AnnotationMode::Destroyed;
        self.strokes.clear();
        self.active_stroke = None;
        self.texts.clear();
        self.active_text = None;
        self.undo_stack.clear();
        self.redo_strokes.clear();
        self.redo_texts.clear();
        self.prev_mouse_down = false;
        if had_strokes {
            self.bump_strokes();
        }
    }

    fn undo(&mut self) {
        self.commit_active_text();
        self.finish_active_stroke();
        match self.undo_stack.pop() {
            Some(UndoEntry::Stroke) => {
                if let Some(stroke) = self.strokes.pop() {
                    self.redo_strokes.push(stroke);
                    self.bump_strokes();
                }
            }
            Some(UndoEntry::Text) => {
                if let Some(text) = self.texts.pop() {
                    self.redo_texts.push(text);
                }
            }
            Some(UndoEntry::Clear { strokes, texts }) => {
                let restored_strokes = !strokes.is_empty();
                self.strokes = strokes;
                self.texts = texts;
                if restored_strokes {
                    self.bump_strokes();
                }
            }
            None => {}
        }
    }

    fn redo(&mut self) {
        if let Some(stroke) = self.redo_strokes.pop() {
            self.strokes.push(stroke);
            self.undo_stack.push(UndoEntry::Stroke);
            self.bump_strokes();
        } else if let Some(text) = self.redo_texts.pop() {
            self.texts.push(text);
            self.undo_stack.push(UndoEntry::Text);
        }
    }

    fn apply_action(&mut self, action: AnnotationAction) {
        match action {
            AnnotationAction::Toggle => match self.mode {
                AnnotationMode::Destroyed | AnnotationMode::Pinned => {
                    self.mode = AnnotationMode::Editing;
                    self.prev_mouse_down = false;
                }
                AnnotationMode::Editing => {
                    self.commit_active_text();
                    self.finish_active_stroke();
                    self.mode = AnnotationMode::Pinned;
                    self.prev_mouse_down = false;
                }
            },
            AnnotationAction::Clear => {
                if self.mode != AnnotationMode::Destroyed {
                    self.clear_canvas();
                }
            }
            AnnotationAction::Destroy => {
                self.destroy_canvas();
            }
        }
    }

    fn rect_contains(rect: UiRect, x: f32, y: f32) -> bool {
        x >= rect.x && x <= rect.x + rect.w && y >= rect.y && y <= rect.y + rect.h
    }

    fn point_in_toolbar(&self, x: f32, y: f32) -> bool {
        self.mode == AnnotationMode::Editing && Self::rect_contains(self.toolbar_rect, x, y)
    }

    fn handle_pointer(&mut self, input: &Input) {
        if self.mode != AnnotationMode::Editing {
            self.prev_mouse_down = false;
            return;
        }
        let (x, y) = input.cursor();
        let down = input.mouse_down(optics_ui::MouseButton::Left);
        let just_pressed = down && !self.prev_mouse_down;
        let just_released = !down && self.prev_mouse_down;
        self.prev_mouse_down = down;

        if just_pressed {
            if self.point_in_toolbar(x, y) {
                return;
            }
            if self.tool == AnnotationTool::Text {
                self.commit_active_text();
                self.active_text = Some(ActiveTextDraft {
                    position: (x, y),
                    color: self.current_color(),
                    field: TextField::default(),
                });
            } else {
                self.commit_active_text();
                self.active_stroke = Some(AnnotationStroke {
                    tool: self.tool,
                    color: self.current_color(),
                    width: self.tool.stroke_width(),
                    points: vec![(x, y)],
                });
                self.bump_strokes();
            }
        } else if down {
            if let Some(stroke) = self.active_stroke.as_mut() {
                match stroke.tool {
                    AnnotationTool::Pen | AnnotationTool::Highlighter => {
                        let push = stroke.points.last().is_none_or(|&(lx, ly)| {
                            let dx = x - lx;
                            let dy = y - ly;
                            dx * dx + dy * dy >= MIN_POINT_DISTANCE_SQ
                        });
                        if push {
                            stroke.points.push((x, y));
                            self.bump_strokes();
                        }
                    }
                    AnnotationTool::Arrow | AnnotationTool::Rect => {
                        if stroke.points.len() < 2 {
                            stroke.points.push((x, y));
                        } else {
                            stroke.points[1] = (x, y);
                        }
                        self.bump_strokes();
                    }
                    AnnotationTool::Text => {}
                }
            }
        } else if just_released {
            self.finish_active_stroke();
        }
    }

    fn render_texts(&self, frame: &mut Frame) {
        let original_theme = frame.theme();
        for (idx, note) in self.texts.iter().enumerate() {
            Self::render_one_text(
                frame,
                &format!("tessera-annotation-text-{idx}"),
                note.position,
                note.color,
                &note.text,
                false,
            );
        }
        if let Some(draft) = &self.active_text {
            Self::render_active_draft(frame, draft);
        }
        frame.set_theme(original_theme);
    }

    fn render_active_draft(frame: &mut Frame, draft: &ActiveTextDraft) {
        let full = draft.field.text();
        let raw_cursor = draft.field.cursor_byte().min(full.len());
        let cursor = if full.is_char_boundary(raw_cursor) {
            raw_cursor
        } else {
            full.len()
        };
        let preedit = draft.field.preedit_text();
        let before = &full[..cursor];
        let after = &full[cursor..];
        let measure_str = match preedit {
            Some(pre) => format!("{before}{pre}{after}|"),
            None => format!("{before}|{after}"),
        };
        let font_size = 18.0;
        let metrics = frame.measure_text(&measure_str, font_size);
        let pad_x = 10.0;
        let pad_y = 6.0;
        let rect = UiRect {
            x: draft.position.0,
            y: draft.position.1,
            w: (metrics.width + pad_x * 2.0).max(36.0),
            h: (metrics.height + pad_y * 2.0).max(30.0),
        };
        let fg = Color::rgba(
            draft.color[0],
            draft.color[1],
            draft.color[2],
            draft.color[3],
        );
        let opts = LayoutOpts {
            bg: Color::rgba(14, 18, 26, 215),
            border: Color::rgba(235, 245, 255, 210),
            border_width: 1.0,
            corner_radii: CornerRadii::uniform(8.0),
            ..materials::surface_layout()
        };
        frame.set_theme(frame.theme().with_fg(fg));
        frame.place(
            "tessera-annotation-text-draft",
            &materials::chrome_place(rect, opts),
            |frame| {
                frame
                    .row()
                    .with_opts(&LayoutOpts {
                        width: rect.w,
                        height: rect.h,
                        padding: Insets::xy(pad_x, pad_y),
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|frame| {
                        let mut spans = Vec::with_capacity(4);
                        if !before.is_empty() {
                            spans.push(TextSpan::new(before));
                        }
                        if let Some(pre) = preedit {
                            spans.push(TextSpan::new(pre).underline());
                        }
                        spans.push(TextSpan::new("|"));
                        if !after.is_empty() {
                            spans.push(TextSpan::new(after));
                        }
                        frame.rich_text(&spans).size(font_size).show();
                    });
            },
        );
    }

    fn render_one_text(
        frame: &mut Frame,
        id: &str,
        position: (f32, f32),
        color: [u8; 4],
        text: &str,
        editing: bool,
    ) {
        let display_text = if editing {
            format!("{text}|")
        } else {
            text.to_owned()
        };
        let font_size = 18.0;
        let metrics = frame.measure_text(&display_text, font_size);
        let pad_x = 10.0;
        let pad_y = 6.0;
        let rect = UiRect {
            x: position.0,
            y: position.1,
            w: (metrics.width + pad_x * 2.0).max(36.0),
            h: (metrics.height + pad_y * 2.0).max(30.0),
        };
        let fg = Color::rgba(color[0], color[1], color[2], color[3]);
        let bg = Color::rgba(14, 18, 26, if editing { 215 } else { 175 });
        let border = if editing {
            Color::rgba(235, 245, 255, 210)
        } else {
            Color::rgba(color[0], color[1], color[2], 120)
        };
        let opts = LayoutOpts {
            bg,
            border,
            border_width: 1.0,
            corner_radii: CornerRadii::uniform(8.0),
            ..materials::surface_layout()
        };
        frame.set_theme(frame.theme().with_fg(fg));
        frame.place(id, &materials::chrome_place(rect, opts), |frame| {
            frame
                .row()
                .with_opts(&LayoutOpts {
                    width: rect.w,
                    height: rect.h,
                    padding: Insets::xy(pad_x, pad_y),
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|frame| {
                    frame.label_with(
                        &display_text,
                        &optics_ui::LabelOpts {
                            size: font_size,
                            ..Default::default()
                        },
                    );
                });
        });
    }

    fn render_toolbar(&mut self, frame: &mut Frame, display: (f32, f32)) {
        // Swatch strip occupies a dedicated right-aligned pill band beside the
        // tool and action buttons so 5 colors never crowd or overflow text buttons.
        let swatches_total_w =
            PALETTE.len() as f32 * SWATCH_SIZE + (PALETTE.len() - 1) as f32 * SWATCH_GAP;
        let buttons_band_w = 620.0;
        let toolbar_w = (buttons_band_w + swatches_total_w + TOOLBAR_PAD_X * 3.0)
            .min((display.0 - 24.0).max(360.0));
        let rect = UiRect {
            x: ((display.0 - toolbar_w) * 0.5).round(),
            y: (display.1 - TOOLBAR_HEIGHT - TOOLBAR_BOTTOM_MARGIN).max(8.0),
            w: toolbar_w,
            h: TOOLBAR_HEIGHT,
        };
        self.toolbar_rect = rect;

        let panel_opts = LayoutOpts {
            bg: Color::rgba(16, 20, 28, 228),
            border: Color::rgba(225, 238, 255, 72),
            border_width: 1.0,
            corner_radii: CornerRadii::uniform(TOOLBAR_HEIGHT * 0.5),
            ..materials::surface_layout()
        };

        let mut next_tool = self.tool;
        let mut next_color = self.color_index;
        let mut do_undo = false;
        let mut do_clear = false;
        let mut do_pin = false;
        let mut do_destroy = false;

        let original_theme = frame.theme();
        frame.set_theme(original_theme.with_fg(self.design.floating_foreground.primary));
        frame.place(
            "tessera-annotation-toolbar",
            &materials::chrome_place(rect, panel_opts),
            |frame| {
                frame
                    .row()
                    .with_opts(&LayoutOpts {
                        width: rect.w,
                        height: rect.h,
                        padding: Insets::xy(TOOLBAR_PAD_X, 6.0),
                        gap: TOOLBAR_GAP,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|frame| {
                        for tool in AnnotationTool::ALL {
                            let label = if self.tool == tool {
                                format!("[{}]", tool.label())
                            } else {
                                tool.label().to_owned()
                            };
                            if frame.button(&label) {
                                next_tool = tool;
                            }
                        }
                        for (idx, rgba) in PALETTE.iter().enumerate() {
                            let selected = self.color_index == idx;
                            let swatch_col = Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3]);
                            let swatch_style = Style::new()
                                .with_bg(swatch_col)
                                .with_bg_hover(swatch_col)
                                .with_bg_pressed(swatch_col)
                                .with_border(if selected {
                                    Color::rgba(255, 255, 255, 245)
                                } else {
                                    Color::rgba(255, 255, 255, 64)
                                })
                                .with_border_width(if selected { 2.0 } else { 1.0 })
                                .with_corner_radius(SWATCH_SIZE * 0.5)
                                .with_padding(0.0);
                            if frame
                                .action(&format!("##annotation-swatch-{idx}"))
                                .width(SWATCH_SIZE)
                                .height(SWATCH_SIZE)
                                .style(swatch_style)
                                .active(selected)
                                .show()
                                .clicked
                            {
                                next_color = idx;
                            }
                        }
                        if frame.button("Undo") {
                            do_undo = true;
                        }
                        if frame.button("Clear") {
                            do_clear = true;
                        }
                        if frame.button("Pin") {
                            do_pin = true;
                        }
                        if frame.button("Close") {
                            do_destroy = true;
                        }
                    });
            },
        );
        frame.set_theme(original_theme);

        if next_tool != self.tool {
            self.commit_active_text();
            self.tool = next_tool;
        }
        if next_color != self.color_index {
            self.color_index = next_color;
            let color = self.current_color();
            if let Some(draft) = self.active_text.as_mut() {
                draft.color = color;
            }
        }
        if do_undo {
            self.undo();
        }
        if do_clear {
            self.clear_canvas();
        }
        if do_pin {
            self.apply_action(AnnotationAction::Toggle);
        }
        if do_destroy {
            self.destroy_canvas();
        }
    }
}

impl Chrome for ScreenAnnotation {
    fn layer(&self) -> ChromeLayer {
        ChromeLayer::Annotation
    }

    fn requires_composition(&self) -> bool {
        self.mode != AnnotationMode::Destroyed
    }

    fn persistent_decoration(&self) -> bool {
        self.mode == AnnotationMode::Pinned
    }

    fn annotation_active(&self) -> bool {
        self.mode != AnnotationMode::Destroyed
    }

    fn annotation_revision(&self) -> u64 {
        self.stroke_revision
    }

    fn annotation_strokes(&self) -> Vec<AnnotationStroke> {
        self.visible_strokes()
    }

    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        self.mode == AnnotationMode::Editing
    }

    fn captures_keyboard(&self) -> bool {
        self.mode == AnnotationMode::Editing
    }

    fn text_input_state(&self) -> Option<TextInputState> {
        (self.mode == AnnotationMode::Editing)
            .then(|| self.active_text.as_ref().map(|draft| draft.field.context()))
            .flatten()
    }

    fn edit_text(&mut self, edit: TextEdit, out: &mut ChromeEvents) {
        if self.mode != AnnotationMode::Editing {
            return;
        }
        if let Some(draft) = self.active_text.as_mut()
            && draft.field.apply(edit)
        {
            out.scene_changed = true;
        }
    }

    fn cursor_shape_at(
        &self,
        x: f32,
        y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<CursorShape> {
        if self.mode != AnnotationMode::Editing {
            return None;
        }
        if self.point_in_toolbar(x, y) {
            return Some(CursorShape::Default);
        }
        Some(match self.tool {
            AnnotationTool::Text => CursorShape::Text,
            _ => CursorShape::Crosshair,
        })
    }

    fn command(&mut self, command: &ChromeCommand<'_>, out: &mut ChromeEvents) {
        if let ChromeCommand::Annotation(action) = command {
            self.apply_action(*action);
            out.scene_changed = true;
        }
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        if let ChromeUpdate::Appearance(design) = update {
            self.design = *design;
        }
    }

    fn key_char(&mut self, kc: &KeyChar, out: &mut ChromeEvents) {
        if self.mode != AnnotationMode::Editing {
            return;
        }
        // Active inline text editing delegates to TextField (preserving IME
        // preedit composition so Escape/Return commit preedit first).
        if let Some(draft) = self.active_text.as_mut() {
            if draft.field.composing() {
                draft.field.key(kc);
                out.scene_changed = true;
                return;
            }
            if kc.keysym == XKB_KEY_Escape || kc.keysym == XKB_KEY_Return {
                self.commit_active_text();
                out.scene_changed = true;
                return;
            }
            if !kc.mods.has(Mods::ALT) && !kc.mods.has(Mods::SUPER) && draft.field.key(kc) {
                out.scene_changed = true;
            }
            return;
        }

        if kc.keysym == XKB_KEY_Escape {
            // Exit editing into Pinned passthrough mode: annotations stay
            // visible and underlying windows become interactive.
            self.apply_action(AnnotationAction::Toggle);
            out.scene_changed = true;
            return;
        }

        let ctrl = kc.mods.has(Mods::CTRL);
        let shift = kc.mods.has(Mods::SHIFT);
        match kc.ch.map(|c| c.to_ascii_lowercase()) {
            Some('1') if !ctrl => {
                self.tool = AnnotationTool::Pen;
                out.scene_changed = true;
            }
            Some('2') if !ctrl => {
                self.tool = AnnotationTool::Highlighter;
                out.scene_changed = true;
            }
            Some('3') if !ctrl => {
                self.tool = AnnotationTool::Arrow;
                out.scene_changed = true;
            }
            Some('4') if !ctrl => {
                self.tool = AnnotationTool::Rect;
                out.scene_changed = true;
            }
            Some('5') if !ctrl => {
                self.tool = AnnotationTool::Text;
                out.scene_changed = true;
            }
            Some('z') if ctrl && shift => {
                self.redo();
                out.scene_changed = true;
            }
            Some('z') if ctrl => {
                self.undo();
                out.scene_changed = true;
            }
            Some('y') if ctrl => {
                self.redo();
                out.scene_changed = true;
            }
            Some('l') if ctrl => {
                self.clear_canvas();
                out.scene_changed = true;
            }
            _ => {}
        }
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
        if self.mode == AnnotationMode::Destroyed {
            return;
        }
        self.handle_pointer(input);
        self.render_texts(frame);
        if self.mode == AnnotationMode::Editing {
            self.render_toolbar(frame, input.display_size());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_state_lifecycle_preserves_marks_in_pinned_and_clear_keeps_canvas_alive() {
        let mut ann = ScreenAnnotation::new();
        let mut events = ChromeEvents::default();
        assert_eq!(ann.mode(), AnnotationMode::Destroyed);
        assert!(!ann.requires_composition());
        assert!(!ann.captures_keyboard());

        // 1. Toggle creates and enters Editing mode.
        ann.command(
            &ChromeCommand::Annotation(AnnotationAction::Toggle),
            &mut events,
        );
        assert_eq!(ann.mode(), AnnotationMode::Editing);
        assert!(ann.requires_composition());
        assert!(ann.captures_keyboard());

        // Add a stroke and a text note.
        ann.strokes.push(AnnotationStroke {
            tool: AnnotationTool::Pen,
            color: [245, 250, 255, 255],
            width: 3.0,
            points: vec![(10.0, 10.0), (50.0, 40.0)],
        });
        ann.bump_strokes();
        let rev_after_stroke = ann.stroke_revision();
        ann.texts.push(AnnotationText {
            position: (100.0, 100.0),
            color: [245, 250, 255, 255],
            text: "Key point".into(),
        });

        // 2. Escape exits editing into Pinned (passthrough) — marks stay visible,
        //    input passes completely through to underlying windows.
        ann.key_char(
            &KeyChar {
                keysym: XKB_KEY_Escape,
                ch: None,
                mods: Mods::NONE,
            },
            &mut events,
        );
        assert_eq!(ann.mode(), AnnotationMode::Pinned);
        assert!(ann.requires_composition());
        assert!(!ann.captures_keyboard());
        let workspaces = tessera_desktop::workspace::WorkspaceModel::new().snapshot();
        assert!(!ann.captures_pointer(200.0, 200.0, (1920.0, 1080.0), &[], &workspaces));
        assert_eq!(ann.visible_strokes().len(), 1);
        assert_eq!(ann.texts.len(), 1);

        // 3. Clear empties canvas content, bumps stroke_revision for damage,
        //    and does NOT destroy the canvas.
        ann.command(
            &ChromeCommand::Annotation(AnnotationAction::Clear),
            &mut events,
        );
        assert_eq!(ann.mode(), AnnotationMode::Pinned);
        assert!(ann.requires_composition());
        assert!(ann.visible_strokes().is_empty());
        assert!(ann.texts.is_empty());
        assert_ne!(ann.stroke_revision(), rev_after_stroke);

        // 4. Undo after Clear restores the cleared content and bumps revision.
        let rev_after_clear = ann.stroke_revision();
        ann.undo();
        assert_eq!(ann.visible_strokes().len(), 1);
        assert_eq!(ann.texts.len(), 1);
        assert_ne!(ann.stroke_revision(), rev_after_clear);

        // 5. Destroy tears down the canvas completely and bumps revision so
        //    compositor damage clears the final stroke pixels.
        let rev_before_destroy = ann.stroke_revision();
        ann.command(
            &ChromeCommand::Annotation(AnnotationAction::Destroy),
            &mut events,
        );
        assert_eq!(ann.mode(), AnnotationMode::Destroyed);
        assert!(!ann.requires_composition());
        assert!(ann.visible_strokes().is_empty());
        assert!(ann.texts.is_empty());
        assert_ne!(ann.stroke_revision(), rev_before_destroy);
    }

    #[test]
    fn text_tool_supports_ime_preedit_and_cjk_commit() {
        let mut ann = ScreenAnnotation::new();
        let mut events = ChromeEvents::default();
        ann.command(
            &ChromeCommand::Annotation(AnnotationAction::Toggle),
            &mut events,
        );
        ann.tool = AnnotationTool::Text;
        ann.active_text = Some(ActiveTextDraft {
            position: (120.0, 200.0),
            color: PALETTE[0],
            field: TextField::default(),
        });

        // IME is enabled while an inline text draft is open.
        assert!(ann.text_input_state().is_some());

        // Commit CJK text through IME edit_text.
        ann.edit_text(
            TextEdit {
                commit: Some("架构重点".to_owned()),
                ..Default::default()
            },
            &mut events,
        );
        assert!(events.scene_changed);

        // Return commits the draft into persistent texts and disables IME.
        ann.key_char(
            &KeyChar {
                keysym: XKB_KEY_Return,
                ch: None,
                mods: Mods::NONE,
            },
            &mut events,
        );
        assert!(ann.text_input_state().is_none());
        assert_eq!(ann.texts.len(), 1);
        assert_eq!(ann.texts[0].text, "架构重点");
    }

    #[test]
    fn stroke_logical_bounds_encloses_arrow_and_pen_extents() {
        let arrow = AnnotationStroke {
            tool: AnnotationTool::Arrow,
            color: PALETTE[1],
            width: 3.0,
            points: vec![(100.0, 200.0), (300.0, 250.0)],
        };
        let bounds = arrow.logical_bounds().expect("arrow bounds");
        assert!(bounds.origin.x <= 75);
        assert!(bounds.origin.y <= 175);
        assert!(bounds.origin.x + bounds.size.w >= 325);
        assert!(bounds.origin.y + bounds.size.h >= 275);
    }
}
