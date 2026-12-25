//! Aperture — interactive screenshot region selector and pixel colour picker.
//!
//! A modal, full-screen overlay activated by the Print key or by a frozen-frame
//! portal pick (`PickerMode::Region`, `PickerMode::Pixel`, ADR-0054). ScreenCast
//! target picking (`Window`, `Workspace`, `Output`) runs live in Vista instead
//! of freezing the desktop.
//!
//! - `Region` drags a rectangle; releasing stages the selection until Enter/Space
//!   confirms or Escape cancels.
//! - `Pixel` draws a compact optical loupe; a click records the picked point
//!   for [`Aperture::take_picked_point`].
//!
//! Escape always cancels a picker session for
//! [`Aperture::take_pick_cancelled`].

use optics_ui::{Align, Color, Frame, Input, LayoutOpts, Rect as UiRect, Style};
use tessera_design::{Design, materials};

use crate::types::PickerMode;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::input::KeyAction;
use tessera_primitives::input::KeyChar;
use tessera_primitives::input::key_action;
use tessera_shell::component::{
    Chrome, ChromeEvents, ChromeUpdate, CursorShape, Localizer, Message, ellipsize,
};

/// Minimum drag distance in logical pixels before a release is treated as a
/// real selection rather than an accidental tap.
const MIN_DRAG: f32 = 8.0;

/// Optical character of the pixel-picking loupe — the only picker body
/// body left. It uses the same full-strength blur as Reel
/// without introducing another component-local material.
const PIXEL_LENS_SIZE: f32 = 48.0;
/// Selection border weight: thin enough to read as a marquee, thick enough
/// to stay visible against any desktop content.
const SELECTION_BORDER_WIDTH: f32 = 1.5;
const STATUS_PAD: f32 = 8.0;
const STATUS_MARGIN: f32 = 12.0;
/// Sub-logical-pixel bands keep the inverse rounded-corner mask smooth on
/// both 1× and HiDPI outputs without creating extra floating optics-ui layers.
const SCRIM_CORNER_BAND_HEIGHT: f32 = 0.5;

#[derive(Debug, Clone, Copy, Default)]
struct Point {
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, Copy)]
struct CornerBand {
    height: f32,
    inset: f32,
}

/// The screenshot region selector / portal picker chrome component.
pub struct Aperture {
    active: bool,
    /// Current interaction; `Region` outside picker sessions.
    mode: PickerMode,
    /// Whether the session was opened for an IPC pick (ADR-0054) rather than
    /// the Print key. Picker sessions emit the pick events and are the only
    /// ones [`Aperture::cancel_pick`] may interrupt.
    picker: bool,
    /// Press origin in logical pixels while a drag is in progress.
    anchor: Option<Point>,
    /// Current cursor position in logical pixels.
    current: Point,
    /// Selection staged by a completed drag, waiting for explicit
    /// confirmation. Drawn like the live drag rect but persistent.
    confirmed: Option<tessera_primitives::Rect>,
    /// The design snapshot the selector paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`tessera_shell::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
    pending_region: Option<tessera_primitives::Rect>,
    pending_picked_point: Option<tessera_primitives::Point>,
    pending_pick_cancelled: bool,
}

impl Default for Aperture {
    fn default() -> Self {
        Aperture::new()
    }
}

impl Aperture {
    pub fn new() -> Self {
        Self {
            active: false,
            mode: PickerMode::Region,
            picker: false,
            anchor: None,
            current: Point::default(),
            confirmed: None,
            design: Design::dark(),
            pending_region: None,
            pending_picked_point: None,
            pending_pick_cancelled: false,
        }
    }

    /// Whether Aperture is currently active.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Drain the region Aperture asked to capture this frame, if any.
    pub fn take_region(&mut self) -> Option<tessera_primitives::Rect> {
        self.pending_region.take()
    }

    /// Drain the point the pixel picker was clicked at this frame, if any.
    pub fn take_picked_point(&mut self) -> Option<tessera_primitives::Point> {
        self.pending_picked_point.take()
    }

    /// Drain whether an IPC picker session was dismissed without picking.
    pub fn take_pick_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.pending_pick_cancelled)
    }

    /// Open the selector, or close it if it is already active. The next frame
    /// will render the overlay and capture input until the user confirms or
    /// cancels.
    pub fn start(&mut self) {
        if self.active {
            self.reset();
        } else {
            self.open(PickerMode::Region, false);
        }
    }

    fn open(&mut self, mode: PickerMode, picker: bool) {
        self.active = true;
        self.mode = mode;
        self.picker = picker;
        self.anchor = None;
        self.confirmed = None;
    }

    /// Whether the selector is currently open.
    pub fn active(&self) -> bool {
        self.active
    }

    /// Compute the dragged rectangle from anchor and current cursor, clamped
    /// to non-negative size.
    fn drag_rect(&self) -> Option<tessera_primitives::Rect> {
        let anchor = self.anchor?;
        self.drag_rect_at(anchor, self.current)
    }

    /// Rectangle of a drag from `anchor` to `cursor`, independent of the
    /// component's live drag state.
    fn drag_rect_at(&self, anchor: Point, cursor: Point) -> Option<tessera_primitives::Rect> {
        let x = anchor.x.min(cursor.x).round() as i32;
        let y = anchor.y.min(cursor.y).round() as i32;
        let w = (anchor.x.max(cursor.x) - x as f32).round() as i32;
        let h = (anchor.y.max(cursor.y) - y as f32).round() as i32;
        Some(tessera_primitives::Rect::new(x, y, w.max(0), h.max(0)))
    }

    /// The rectangle currently shown: the staged selection once a drag has
    /// completed, otherwise the in-progress drag.
    fn shown_rect(&self) -> Option<tessera_primitives::Rect> {
        self.confirmed.or_else(|| self.drag_rect())
    }

    /// Advance the region-drag state from explicit input edges. Releasing the
    /// pointer never confirms: it stages the rect into `confirmed` and the
    /// overlay stays up. A new press starts a fresh drag, discarding the
    /// staged selection.
    fn update_pointer(&mut self, cursor: Point, pressed: bool, released: bool) {
        self.current = cursor;

        if pressed {
            self.anchor = Some(cursor);
            self.confirmed = None;
            return;
        }
        let Some(anchor) = self.anchor else {
            return;
        };
        if !released {
            return;
        }

        self.anchor = None;
        let dx = (cursor.x - anchor.x).abs();
        let dy = (cursor.y - anchor.y).abs();
        if dx >= MIN_DRAG || dy >= MIN_DRAG {
            self.confirmed = self
                .drag_rect_at(anchor, cursor)
                .filter(|rect| rect.size.w > 0 && rect.size.h > 0);
        }
    }

    /// Emit the staged selection through the chrome events and close. Used by
    /// the confirm keys; pointer confirmation goes through the same path. A
    /// picker session confirmed with no staged selection counts as a cancel,
    /// so the waiting IPC request never hangs on a closed overlay.
    fn confirm(&mut self, _out: &mut ChromeEvents) {
        if let Some(rect) = self.confirmed.or_else(|| self.drag_rect())
            && rect.size.w > 0
            && rect.size.h > 0
        {
            self.pending_region = Some(rect);
        } else if self.picker {
            self.pending_pick_cancelled = true;
        }
        self.reset();
    }

    fn reset(&mut self) {
        self.active = false;
        self.picker = false;
        self.anchor = None;
        self.confirmed = None;
    }

    /// The pixel-picking loupe's painted body. Only the loupe supplies one —
    /// it is an optical instrument. Region, window, and output targets are
    /// markers over pixels the user is about to capture; blurring or
    /// refracting them would obscure exactly what is being framed, so those
    /// modes render plain optics-ui borders instead.
    fn loupe_body_rect(&self, display: (f32, f32)) -> Option<UiRect> {
        match self.mode {
            PickerMode::Region => None,
            PickerMode::Pixel => {
                let w = PIXEL_LENS_SIZE.min(display.0.max(1.0));
                let h = PIXEL_LENS_SIZE.min(display.1.max(1.0));
                Some(UiRect {
                    x: (self.current.x - w * 0.5).clamp(0.0, (display.0 - w).max(0.0)),
                    y: (self.current.y - h * 0.5).clamp(0.0, (display.1 - h).max(0.0)),
                    w,
                    h,
                })
            }
        }
        .filter(|rect| rect.w > 0.0 && rect.h > 0.0)
    }

    fn loupe_radius(&self, rect: UiRect) -> f32 {
        self.design
            .radii
            .panel_lg
            .min(rect.w * 0.5)
            .min(rect.h * 0.5)
    }

    /// The rect the scrim must leave undimmed. This is the pick target
    /// itself — the region being framed, the hovered window or output, or
    /// the pixel loupe.
    fn scrim_hole(&self, display: (f32, f32)) -> Option<UiRect> {
        match self.mode {
            PickerMode::Region => self
                .shown_rect()
                .and_then(|rect| (rect.size.w > 0 && rect.size.h > 0).then_some(to_ui(rect))),
            PickerMode::Pixel => self.loupe_body_rect(display),
        }
    }

    /// Dim only outside the active optical body. A full-screen translucent
    /// placement would dim the already-composited Liquid Glass along with the
    /// desktop and collapse it back into a classic flat selection rectangle.
    /// Dim everything outside the active pick target. Region, window, and
    /// output holes are square: what is inside the border is exactly what
    /// will be captured, with no corners previewed as excluded that the
    /// capture actually includes. Only the pixel loupe keeps a rounded
    /// body, so only it gets corner infill.
    fn render_scrim(&self, frame: &mut Frame, display: (f32, f32), hole: Option<UiRect>) {
        let scrim = LayoutOpts {
            bg: self.design.colors.modal_scrim.with_alpha(128),
            ..materials::surface_layout()
        };
        let full = UiRect {
            x: 0.0,
            y: 0.0,
            w: display.0,
            h: display.1,
        };
        let regions = scrim_regions(full, hole);
        for (index, rect) in regions.into_iter().enumerate() {
            if rect.w <= 0.0 || rect.h <= 0.0 {
                continue;
            }
            frame.place(
                &format!("tessera-aperture-scrim-{index}"),
                &materials::chrome_place(rect, scrim),
                |_| {},
            );
        }
        if let Some(hole) = hole.filter(|_| self.mode == PickerMode::Pixel) {
            render_rounded_scrim_corners(frame, hole, self.loupe_radius(hole), scrim.bg);
        }
    }

    fn render_status_pill(
        frame: &mut Frame,
        id: &str,
        text: &str,
        anchor: UiRect,
        display: (f32, f32),
        selected: bool,
        design: &Design,
    ) {
        let max_text_width = (display.0 - 2.0 * (STATUS_MARGIN + STATUS_PAD)).max(1.0);
        let text = ellipsize(frame, text, design.typography.label, max_text_width);
        let metrics = frame.measure_text(&text, design.typography.label);
        let size = (
            metrics.width + STATUS_PAD * 2.0,
            metrics.height + STATUS_PAD * 2.0,
        );
        let rect = status_rect(anchor, size, display);
        let mut material = materials::selection(design, selected);
        material.corner_radii = optics_ui::CornerRadii::uniform(rect.h * 0.5);

        let original_theme = frame.theme();
        frame.set_theme(original_theme.with_fg(design.floating_foreground.primary));
        frame.place(id, &materials::chrome_place(rect, material), |frame| {
            // A row's cross axis is vertical. With an explicitly measured body
            // and equal padding on both sides, the compact glyph box is centred
            // on both axes instead of inheriting the regular label's theme pad.
            frame
                .row()
                .with_opts(&LayoutOpts {
                    width: rect.w,
                    height: rect.h,
                    padding: optics_ui::Insets::all(STATUS_PAD),
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|frame| {
                    frame.push_style(
                        Style::new()
                            .with_outline_color(design.floating_foreground.contour)
                            .with_outline_width(design.floating_foreground.text_contour_width),
                    );
                    frame.label_with(
                        &text,
                        &optics_ui::LabelOpts {
                            size: design.typography.label,
                            ..Default::default()
                        },
                    );
                    frame.pop_style();
                });
        });
        frame.set_theme(original_theme);
    }

    /// Draw the region-mode overlay: selection rect, dimensions label, and
    /// the confirm hint once a selection is staged.
    ///
    /// The selection is a tool, not a surface: it marks the pixels that will
    /// enter the PNG. A Liquid Glass body here would blur and refract the
    /// very content the user is framing, so the interior stays untouched and
    /// a square-cornered border alone marks the boundary.
    fn render_region(&self, frame: &mut Frame, display: (f32, f32), i18n: &Localizer) {
        let Some(rect) = self.shown_rect() else {
            return;
        };
        let body_rect = UiRect {
            x: rect.origin.x as f32,
            y: rect.origin.y as f32,
            w: rect.size.w.max(1) as f32,
            h: rect.size.h.max(1) as f32,
        };

        let design = &self.design;
        let border = LayoutOpts {
            bg: Color::TRANSPARENT,
            border: design.colors.modal_scrim_text.with_alpha(230),
            border_width: SELECTION_BORDER_WIDTH,
            corner_radii: optics_ui::CornerRadii::uniform(0.0),
            ..materials::surface_layout()
        };
        frame.place(
            "tessera-aperture-selection",
            &materials::chrome_place(body_rect, border),
            |_| {},
        );

        // One measured status pill is content inside the loupe body, not a
        // second outlined material. It expands to include the confirmation
        // hint after the drag is staged.
        if rect.size.w > 0 && rect.size.h > 0 {
            let dimensions = format!("{} × {}", rect.size.w, rect.size.h);
            let status = if self.confirmed.is_some() {
                format!(
                    "{dimensions}  —  {}",
                    i18n.text(Message::ApertureConfirmHint)
                )
            } else {
                dimensions
            };
            Self::render_status_pill(
                frame,
                "tessera-aperture-status",
                &status,
                body_rect,
                display,
                self.confirmed.is_some(),
                design,
            );
        }
    }

    /// Draw a compact optical loupe instead of classic full-screen crosshair
    /// rules. The analytic body is supplied through `bodies`.
    fn render_pixel_lens(&self, frame: &mut Frame, display: (f32, f32)) {
        let Some(rect) = self.loupe_body_rect(display) else {
            return;
        };
        let design = &self.design;
        let mut material = materials::surface(design, tessera_design::SurfaceRole::Chip);
        material.corner_radii = optics_ui::CornerRadii::uniform(self.loupe_radius(rect));
        materials::place_floating(
            frame,
            "tessera-picker-pixel-lens",
            tessera_design::SurfaceRole::Chip,
            design,
            rect,
            material,
            |_| {},
        );
        frame.place(
            "tessera-picker-pixel-centre",
            &materials::chrome_place(
                UiRect {
                    x: self.current.x.round() - 2.0,
                    y: self.current.y.round() - 2.0,
                    w: 4.0,
                    h: 4.0,
                },
                LayoutOpts {
                    bg: design.floating_foreground.primary,
                    corner_radii: optics_ui::CornerRadii::uniform(2.0),
                    ..materials::surface_layout()
                },
            ),
            |_| {},
        );
    }

    pub fn start_pick(&mut self, mode: PickerMode) {
        self.open(mode, true);
    }

    pub fn cancel_pick(&mut self) {
        if self.picker {
            self.reset();
        }
    }
}

fn to_ui(rect: tessera_primitives::Rect) -> UiRect {
    UiRect {
        x: rect.origin.x as f32,
        y: rect.origin.y as f32,
        w: rect.size.w.max(1) as f32,
        h: rect.size.h.max(1) as f32,
    }
}

fn status_rect(anchor: UiRect, size: (f32, f32), display: (f32, f32)) -> UiRect {
    let w = size.0.min(display.0.max(1.0));
    let h = size.1.min(display.1.max(1.0));
    let inside = anchor.w >= w + STATUS_MARGIN * 2.0 && anchor.h >= h + STATUS_MARGIN * 2.0;
    let x = if inside {
        anchor.x + STATUS_MARGIN
    } else {
        anchor.x + (anchor.w - w) * 0.5
    }
    .clamp(0.0, (display.0 - w).max(0.0));
    let y = if inside {
        anchor.y + STATUS_MARGIN
    } else if anchor.y + anchor.h + STATUS_MARGIN + h <= display.1 {
        anchor.y + anchor.h + STATUS_MARGIN
    } else {
        anchor.y - STATUS_MARGIN - h
    }
    .clamp(0.0, (display.1 - h).max(0.0));
    UiRect { x, y, w, h }
}

fn scrim_regions(full: UiRect, hole: Option<UiRect>) -> [UiRect; 4] {
    let Some(hole) = hole else {
        let empty = UiRect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        return [full, empty, empty, empty];
    };
    let left = hole.x.clamp(full.x, full.x + full.w);
    let top = hole.y.clamp(full.y, full.y + full.h);
    let right = (hole.x + hole.w).clamp(left, full.x + full.w);
    let bottom = (hole.y + hole.h).clamp(top, full.y + full.h);
    [
        UiRect {
            x: full.x,
            y: full.y,
            w: full.w,
            h: top - full.y,
        },
        UiRect {
            x: full.x,
            y: bottom,
            w: full.w,
            h: full.y + full.h - bottom,
        },
        UiRect {
            x: full.x,
            y: top,
            w: left - full.x,
            h: bottom - top,
        },
        UiRect {
            x: right,
            y: top,
            w: full.x + full.w - right,
            h: bottom - top,
        },
    ]
}

/// Horizontal samples of one top rounded corner's inverse mask. Mirroring the
/// bands across both axes fills the four areas outside the rounded loupe body
/// but inside its rectangular bounds. Sampling at each band's centre matches
/// the raster coverage point and avoids a bright seam or dark overlap.
///
/// Only the pixel loupe still needs this: its body is rounded. Region, window,
/// and output targets are square-cornered now, so `scrim_regions` alone leaves
/// their hole exact.
fn rounded_corner_bands(radius: f32) -> Vec<CornerBand> {
    let radius = radius.max(0.0);
    let mut bands = Vec::new();
    let mut y = 0.0;
    while y < radius {
        let height = SCRIM_CORNER_BAND_HEIGHT.min(radius - y);
        let sample_y = y + height * 0.5;
        let dy = radius - sample_y;
        let inset = radius - (radius * radius - dy * dy).max(0.0).sqrt();
        bands.push(CornerBand { height, inset });
        y += height;
    }
    bands
}

fn render_rounded_scrim_corners(frame: &mut Frame, hole: UiRect, radius: f32, color: Color) {
    let bands = rounded_corner_bands(radius);
    if bands.is_empty() {
        return;
    }
    let layer = LayoutOpts {
        gap: 0.0,
        padding: optics_ui::Insets::ZERO,
        cross: Align::Stretch,
        ..materials::surface_layout()
    };
    frame.place(
        "tessera-aperture-scrim-rounded-corners",
        &materials::chrome_place(hole, layer),
        |frame| {
            frame
                .column()
                .with_opts(&LayoutOpts {
                    width: hole.w,
                    height: hole.h,
                    gap: 0.0,
                    padding: optics_ui::Insets::ZERO,
                    cross: Align::Stretch,
                    ..Default::default()
                })
                .show(|frame| {
                    for band in &bands {
                        render_scrim_corner_band(frame, hole.w, *band, color);
                    }
                    let middle = (hole.h - radius * 2.0).max(0.0);
                    if middle > 0.0 {
                        frame.spacer(middle);
                    }
                    for band in bands.iter().rev() {
                        render_scrim_corner_band(frame, hole.w, *band, color);
                    }
                });
        },
    );
}

fn render_scrim_corner_band(frame: &mut Frame, width: f32, band: CornerBand, color: Color) {
    frame
        .row()
        .with_opts(&LayoutOpts {
            width,
            height: band.height,
            gap: 0.0,
            padding: optics_ui::Insets::ZERO,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show(|frame| {
            let inset = band.inset.min(width * 0.5).max(0.0);
            if inset <= f32::EPSILON {
                frame.spacer(width);
                return;
            }
            let fill = LayoutOpts {
                width: inset,
                height: band.height,
                bg: color,
                ..Default::default()
            };
            frame.column().with_opts(&fill).show(|_| {});
            frame.spacer((width - inset * 2.0).max(0.0));
            frame.column().with_opts(&fill).show(|_| {});
        });
}

impl Chrome for Aperture {
    fn layer(&self) -> tessera_shell::ChromeLayer {
        tessera_shell::ChromeLayer::Exclusive
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
        if !self.active {
            return;
        }

        let display = input.display_size();
        let (cx, cy) = input.cursor();
        let cursor = Point { x: cx, y: cy };
        let pressed = input.mouse_pressed(optics_ui::MouseButton::Left);
        match self.mode {
            // Region state is prepared before the compositor queries the
            // matching body geometry, so foreground and optics share one rect.
            PickerMode::Region => {}
            PickerMode::Pixel => {
                self.current = cursor;
                if pressed {
                    self.pending_picked_point = Some(tessera_primitives::Point {
                        x: cursor.x.round() as i32,
                        y: cursor.y.round() as i32,
                    });
                    self.reset();
                }
            }
        }
        if !self.active {
            return;
        }

        let scrim_hole = self.scrim_hole(display);
        self.render_scrim(frame, display, scrim_hole);

        match self.mode {
            PickerMode::Region => self.render_region(frame, display, i18n),
            PickerMode::Pixel => self.render_pixel_lens(frame, display),
        }
    }

    fn captures_keyboard(&self) -> bool {
        self.active
    }

    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        self.active
    }

    fn modal_active(&self) -> bool {
        self.active
    }

    fn requires_composition(&self) -> bool {
        self.active
    }

    fn prepare_frame(
        &mut self,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) {
        if !self.active {
            return;
        }
        let (cx, cy) = input.cursor();
        let cursor = Point { x: cx, y: cy };
        match self.mode {
            PickerMode::Region => self.update_pointer(
                cursor,
                input.mouse_pressed(optics_ui::MouseButton::Left),
                input.mouse_released(optics_ui::MouseButton::Left),
            ),
            PickerMode::Pixel => self.current = cursor,
        }
    }

    fn visible_during_modal(&self) -> bool {
        true
    }

    fn freeze_exclusive_active(&self) -> bool {
        self.active
    }

    fn cursor_shape_at(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<CursorShape> {
        self.active.then_some(CursorShape::Default)
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        if let ChromeUpdate::Appearance(design) = update {
            self.design = *design;
        }
    }

    fn key_char(&mut self, key: &KeyChar, out: &mut ChromeEvents) {
        if !self.active {
            return;
        }
        match key_action(key.keysym, key.ch) {
            KeyAction::Escape => {
                if self.picker {
                    self.pending_pick_cancelled = true;
                }
                self.reset();
            }
            KeyAction::Enter | KeyAction::Char(' ') => match self.mode {
                PickerMode::Region => self.confirm(out),
                PickerMode::Pixel => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
