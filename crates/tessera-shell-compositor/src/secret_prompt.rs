//! The user-consent secret prompt: a modal, centered panel asking for a
//! password or PIN with a masked edit field (the secret vault's password
//! unlock, and any future credential prompt).
//!
//! The flow mirrors the other pickers: [`SecretPrompt::start`] opens
//! the panel, and the user's confirm or cancel is drained through
//! [`SecretPrompt::take_confirmed`] /
//! [`SecretPrompt::take_cancelled`]. Ordinary modal chrome over the
//! live scene: no freeze, no screen-content capture. The edit buffer is
//! zeroized when the panel closes; the confirmed value is handed to the
//! compositor's IPC answer path exactly once (further zeroization is the
//! caller's job — see the portal's vault KDF).

use optics_ui::{Align, Frame, Input, LayoutOpts, Rect};

use crate::types::SecretPromptParams;
use tessera_design::{Design, materials, themes};
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::input::KeyAction;
use tessera_primitives::input::KeyChar;
use tessera_primitives::input::key_action;
use tessera_shell::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, CursorShape, Localizer, Reserved, ellipsize,
};
use tessera_shell::widgets::dialog::ActionButtonStyle;
use tessera_shell::widgets::dialog::DEFAULT_BUTTON_HEIGHT;
use tessera_shell::widgets::dialog::DEFAULT_MODAL_PAD;
use tessera_shell::widgets::dialog::DEFAULT_TITLE_HEIGHT;
use tessera_shell::widgets::dialog::render_action_button;
use tessera_shell::widgets::dialog::{place_modal_panel, place_modal_veil};
use tessera_shell::widgets::geom::contains;
use tessera_shell::widgets::geom::stretch;
use zeroize::Zeroize;

const PANEL_W: f32 = 440.0;
const PANEL_PAD: f32 = DEFAULT_MODAL_PAD;
const TITLE_H: f32 = DEFAULT_TITLE_HEIGHT;
const REASON_H: f32 = 18.0;
const FIELD_H: f32 = 34.0;
const BUTTON_H: f32 = DEFAULT_BUTTON_HEIGHT;
const BUTTON_W: f32 = 88.0;
/// The mask glyph drawn per typed character.
const MASK: &str = "•";

/// The resolved geometry of the panel for one frame.
#[derive(Debug, Clone, Copy)]
struct PromptLayout {
    panel: Rect,
    title: Rect,
    reason: Option<Rect>,
    field: Rect,
    cancel: Rect,
    accept: Rect,
}

impl PromptLayout {
    fn for_display(display: (f32, f32), reserved: Reserved, has_reason: bool) -> PromptLayout {
        let left = reserved.left.max(0) as f32;
        let top = reserved.top.max(0) as f32;
        let usable_w = (display.0 - left - reserved.right.max(0) as f32).max(1.0);
        let usable_h = (display.1 - top - reserved.bottom.max(0) as f32).max(1.0);

        let panel_w = PANEL_W.min((usable_w - 32.0).max(240.0));
        let reason_block = if has_reason { REASON_H + 4.0 } else { 0.0 };
        let panel_h =
            PANEL_PAD + TITLE_H + reason_block + 10.0 + FIELD_H + 10.0 + BUTTON_H + PANEL_PAD;
        let panel = Rect {
            x: left + ((usable_w - panel_w) * 0.5).max(0.0),
            y: top + ((usable_h - panel_h) * 0.5).max(0.0),
            w: panel_w,
            h: panel_h,
        };

        let inner_x = panel.x + PANEL_PAD;
        let inner_w = panel.w - 2.0 * PANEL_PAD;
        let title = Rect {
            x: inner_x,
            y: panel.y + PANEL_PAD,
            w: inner_w,
            h: TITLE_H,
        };
        let reason = has_reason.then_some(Rect {
            x: inner_x,
            y: title.y + title.h + 4.0,
            w: inner_w,
            h: REASON_H,
        });
        let field_y = reason.map(|r| r.y + r.h).unwrap_or(title.y + title.h) + 10.0;
        let field = Rect {
            x: inner_x,
            y: field_y,
            w: inner_w,
            h: FIELD_H,
        };
        let buttons_y = panel.y + panel.h - PANEL_PAD - BUTTON_H;
        let accept = Rect {
            x: panel.x + panel.w - PANEL_PAD - BUTTON_W,
            y: buttons_y,
            w: BUTTON_W,
            h: BUTTON_H,
        };
        let cancel = Rect {
            x: accept.x - BUTTON_W - 8.0,
            y: buttons_y,
            w: BUTTON_W,
            h: BUTTON_H,
        };
        PromptLayout {
            panel,
            title,
            reason,
            field,
            cancel,
            accept,
        }
    }
}

/// The secret-prompt chrome component. Inert until the runtime opens it
/// with [`SecretPrompt::start`].
pub struct SecretPrompt {
    active: bool,
    title: String,
    reason: Option<String>,
    /// The edit buffer; zeroized on close.
    buffer: String,
    modal_reserved: Reserved,
    /// The design snapshot the prompt paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`tessera_shell::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
    pending_confirmed: Option<String>,
    pending_cancelled: bool,
}

impl SecretPrompt {
    pub fn new() -> SecretPrompt {
        SecretPrompt {
            active: false,
            title: String::new(),
            reason: None,
            buffer: String::new(),
            modal_reserved: Reserved::default(),
            design: Design::dark(),
            pending_confirmed: None,
            pending_cancelled: false,
        }
    }

    /// Open the masked secret prompt.
    pub fn start(&mut self, params: SecretPromptParams) {
        self.start_secret_prompt(params);
    }

    /// Force-close the secret prompt without emitting an answer.
    pub fn force_cancel(&mut self) {
        if self.active {
            self.close();
        }
    }

    /// Whether the secret prompt is currently open.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Drain the secret value confirmed this frame, if any.
    pub fn take_confirmed(&mut self) -> Option<String> {
        self.pending_confirmed.take()
    }

    /// Drain whether the prompt was dismissed without a secret.
    pub fn take_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.pending_cancelled)
    }

    /// Confirm the typed secret and close.
    fn confirm(&mut self, _out: &mut ChromeEvents) {
        self.pending_confirmed = Some(std::mem::take(&mut self.buffer));
        self.close();
    }

    /// Emit a cancellation and close.
    fn cancel(&mut self, _out: &mut ChromeEvents) {
        self.pending_cancelled = true;
        self.close();
    }

    fn close(&mut self) {
        self.active = false;
        self.buffer.zeroize();
    }

    fn start_secret_prompt(&mut self, params: SecretPromptParams) {
        self.title = params.title;
        self.reason = params.reason;
        self.buffer.zeroize();
        self.buffer.clear();
        self.active = true;
    }
}

impl Default for SecretPrompt {
    fn default() -> Self {
        SecretPrompt::new()
    }
}

impl Chrome for SecretPrompt {
    fn layer(&self) -> tessera_shell::ChromeLayer {
        tessera_shell::ChromeLayer::Modal
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        if !self.active {
            return;
        }
        let display = input.display_size();
        let cursor = input.cursor();
        let pressed = input.mouse_pressed(optics_ui::MouseButton::Left);
        let design = self.design;
        let layout = PromptLayout::for_display(display, self.modal_reserved, self.reason.is_some());

        let original_theme = frame.theme();
        frame.set_theme(themes::application(&design));

        // The veil first, then the panel: the veil dims the desktop so the panel
        // reads as the only live surface, and the panel's own fill, hairline and
        // painted halo are the whole body. No compositor-side material exists.
        place_modal_veil(frame, display, &design, 1.0);
        place_modal_panel(frame, "tessera-secret-prompt-panel", layout.panel, &design);

        let title = ellipsize(
            frame,
            &self.title,
            design.typography.headline,
            (layout.title.w - frame.theme().padding() * 2.0).max(0.0),
        );
        frame.place(
            "tessera-secret-prompt-title",
            &materials::chrome_place(layout.title, materials::transparent()),
            |frame| {
                frame.row().with_opts(&stretch(layout.title)).show(|frame| {
                    frame.label_with(
                        &title,
                        &optics_ui::LabelOpts {
                            size: design.typography.headline,
                            ..Default::default()
                        },
                    );
                });
            },
        );

        if let Some(reason_rect) = layout.reason {
            let reason = ellipsize(
                frame,
                self.reason.as_deref().unwrap_or_default(),
                design.typography.label,
                reason_rect.w,
            );
            frame.place(
                "tessera-secret-prompt-reason",
                &materials::chrome_place(reason_rect, materials::transparent()),
                |frame| {
                    frame.row().with_opts(&stretch(reason_rect)).show(|frame| {
                        frame.label_with(
                            &reason,
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
        }

        // The masked field: one glyph per character, caret after the last
        // (compositor-owned, like the launcher's search field).
        let masked = MASK.repeat(self.buffer.chars().count());
        let metrics = frame.measure_text(&masked, design.typography.body);
        let font_metrics = frame.measure_text("Ag", design.typography.body);
        frame.place(
            "tessera-secret-prompt-field",
            &materials::chrome_place(
                layout.field,
                LayoutOpts {
                    bg: design.colors.card_surface,
                    border: design.colors.application_border,
                    border_width: design.strokes.hairline,
                    corner_radii: optics_ui::CornerRadii::uniform(design.radii.control),
                    padding: optics_ui::Insets::ZERO,
                    ..materials::surface_layout()
                },
            ),
            |frame| {
                frame
                    .row()
                    .with_opts(&LayoutOpts {
                        width: layout.field.w,
                        height: layout.field.h,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|frame| {
                        frame.spacer(12.0);
                        frame.label_with(
                            &masked,
                            &optics_ui::LabelOpts {
                                size: design.typography.body,
                                ..Default::default()
                            },
                        );
                    });
            },
        );
        frame.place(
            "tessera-secret-prompt-caret",
            &materials::chrome_place(
                Rect {
                    x: layout.field.x + 12.0 + metrics.width,
                    y: layout.field.y + (layout.field.h - font_metrics.height) * 0.5,
                    w: 2.0,
                    h: font_metrics.height,
                },
                LayoutOpts {
                    bg: design.colors.application_text,
                    padding: optics_ui::Insets::ZERO,
                    ..materials::surface_layout()
                },
            ),
            |_| {},
        );

        let cancel_hovered = contains(layout.cancel, cursor.0, cursor.1);
        let accept_hovered = contains(layout.accept, cursor.0, cursor.1);
        let clicked_cancel = pressed && cancel_hovered;
        let clicked_accept = pressed && accept_hovered;
        render_action_button(
            frame,
            "tessera-secret-prompt-cancel",
            layout.cancel,
            "Cancel",
            ActionButtonStyle::Subtle,
            cancel_hovered,
            &design,
        );
        render_action_button(
            frame,
            "tessera-secret-prompt-accept",
            layout.accept,
            "Unlock",
            ActionButtonStyle::Accented,
            accept_hovered,
            &design,
        );

        frame.set_theme(original_theme);

        // Clicks outside the panel are ignored: a secret handover must be a
        // deliberate choice, never an accidental click.
        if clicked_cancel {
            self.cancel(out);
            return;
        }
        if clicked_accept {
            self.confirm(out);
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

    // A pending consent owns the complete chrome band: the Dock, HUD, and
    // toasts stay suppressed until the prompt is answered.
    fn exclusive_presentation_active(&self) -> bool {
        self.active
    }

    fn visible_during_modal(&self) -> bool {
        true
    }

    fn requires_composition(&self) -> bool {
        self.active
    }

    fn cursor_shape_at(
        &self,
        x: f32,
        y: f32,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<CursorShape> {
        if !self.active {
            return None;
        }
        let layout = PromptLayout::for_display(display, self.modal_reserved, self.reason.is_some());
        Some(if contains(layout.field, x, y) {
            CursorShape::Text
        } else {
            CursorShape::Default
        })
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::ModalReserved(reserved) => self.modal_reserved = reserved,
            ChromeUpdate::Appearance(design) => self.design = *design,
            _ => {}
        }
    }

    fn key_char(&mut self, key: &KeyChar, out: &mut ChromeEvents) {
        if !self.active {
            return;
        }
        match key_action(key.keysym, key.ch) {
            KeyAction::Enter => self.confirm(out),
            KeyAction::Escape => self.cancel(out),
            KeyAction::Backspace => {
                self.buffer.pop();
            }
            KeyAction::Char(c) if !c.is_control() => self.buffer.push(c),
            _ => {}
        }
    }

    fn command(&mut self, command: ChromeCommand, out: &mut ChromeEvents) {
        if matches!(command, ChromeCommand::DismissModal) && self.active {
            self.cancel(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> SecretPromptParams {
        SecretPromptParams {
            title: "Unlock Keyring".to_string(),
            reason: Some("The application 'mail' wants access".to_string()),
        }
    }

    fn char_key(c: char) -> KeyChar {
        KeyChar {
            keysym: c as u32,
            ch: Some(c),
            mods: tessera_primitives::input::Mods::NONE,
        }
    }

    #[test]
    fn typed_characters_fill_the_masked_buffer() {
        let mut prompt = SecretPrompt::new();
        prompt.start_secret_prompt(params());
        let mut out = ChromeEvents::default();
        for c in ['s', '3', 'c'] {
            prompt.key_char(&char_key(c), &mut out);
        }
        assert_eq!(prompt.buffer, "s3c");
        prompt.key_char(
            &KeyChar {
                keysym: tessera_primitives::input::XKB_KEY_BackSpace,
                ch: None,
                mods: tessera_primitives::input::Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(prompt.buffer, "s3");
    }

    #[test]
    fn enter_confirms_and_zeroizes_the_buffer() {
        let mut prompt = SecretPrompt::new();
        prompt.start_secret_prompt(params());
        let mut out = ChromeEvents::default();
        for c in ['p', 'w'] {
            prompt.key_char(&char_key(c), &mut out);
        }
        prompt.key_char(
            &KeyChar {
                keysym: tessera_primitives::input::XKB_KEY_Return,
                ch: None,
                mods: tessera_primitives::input::Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(prompt.take_confirmed().as_deref(), Some("pw"));
        assert!(!prompt.is_active());
        assert!(prompt.buffer.is_empty());
    }

    #[test]
    fn escape_cancels_and_zeroizes_the_buffer() {
        let mut prompt = SecretPrompt::new();
        prompt.start_secret_prompt(params());
        let mut out = ChromeEvents::default();
        prompt.key_char(&char_key('x'), &mut out);
        prompt.key_char(
            &KeyChar {
                keysym: tessera_primitives::input::XKB_KEY_Escape,
                ch: None,
                mods: tessera_primitives::input::Mods::NONE,
            },
            &mut out,
        );
        assert!(prompt.take_cancelled());
        assert!(!prompt.is_active());
        assert!(prompt.buffer.is_empty());
    }

    #[test]
    fn the_panic_chord_command_cancels_and_zeroizes_the_buffer() {
        let mut prompt = SecretPrompt::new();
        prompt.start_secret_prompt(params());
        let mut out = ChromeEvents::default();
        prompt.key_char(&char_key('x'), &mut out);
        prompt.command(ChromeCommand::DismissModal, &mut out);
        assert!(prompt.take_cancelled());
        assert!(!prompt.is_active());
        assert!(prompt.buffer.is_empty());
    }

    #[test]
    fn the_active_panel_is_painted_not_material() {
        let mut prompt = SecretPrompt::new();
        let display = (1280.0, 800.0);
        assert!(!prompt.exclusive_presentation_active());

        prompt.start_secret_prompt(params());
        assert!(
            prompt.exclusive_presentation_active(),
            "a password prompt owns the chrome band while it is open"
        );
        // The panel body is a flat painted fill the prompt draws itself; the
        // compositor contributes no material, capture, or blur beneath it.
        let design = Design::dark();
        let body = design
            .surfaces
            .for_role(tessera_design::SurfaceRole::ProminentPanel);
        assert_eq!(
            body.body.components().3,
            255,
            "the panel body is opaque in the default material"
        );
        assert_eq!(body.radius, design.radii.panel_lg);
        // The veil dims the whole output so the panel is the only live surface.
        let veil = materials::modal_scrim(&design, 1.0);
        assert_eq!(veil.corner_radii.tl, 0.0);
        assert!(veil.bg.components().3 > 0);
        let layout =
            PromptLayout::for_display(display, prompt.modal_reserved, prompt.reason.is_some());
        assert_eq!(layout.panel.w, 440.0);
    }
}
