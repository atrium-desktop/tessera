//! The user-consent confirmation dialog: a modal, centered panel asking
//! one question. The yes/no style offers Cancel and an affirmative button
//! (portal consent flows: Account, Access, DynamicLauncher); the grant
//! style offers the four runtime-grant persistences (ADR-0088): Deny,
//! Allow once, This session, Always.
//!
//! The flow mirrors the other pickers: [`ChromeCommand::StartConfirmPick`] opens
//! the panel, and the user's answer travels back through
//! [`ChromeEvents::confirm_pick_answered`]. Ordinary modal chrome over the
//! live scene: no freeze, no screen-content capture.

use optics_ui::{Frame, Input, Rect};

use crate::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, ConfirmAnswer, ConfirmPickParams,
    ConfirmPickStyle, Localizer, Reserved, ellipsize,
};
use crate::widgets::dialog::ActionButtonStyle;
use crate::widgets::dialog::DEFAULT_BUTTON_HEIGHT;
use crate::widgets::dialog::DEFAULT_BUTTON_WIDTH;
use crate::widgets::dialog::DEFAULT_MODAL_PAD;
use crate::widgets::dialog::DEFAULT_MODAL_WIDTH;
use crate::widgets::dialog::DEFAULT_TITLE_HEIGHT;
use crate::widgets::dialog::render_action_button;
use crate::widgets::dialog::render_grant_action_buttons;
use crate::widgets::dialog::{place_modal_panel, place_modal_veil};
use crate::widgets::geom::contains;
use crate::widgets::geom::stretch;
use crate::widgets::geom::stretch_top;
use tessera_design::{Design, materials, themes};
use tessera_desktop::window::Window;
use tessera_primitives::input::KeyAction;
use tessera_primitives::input::KeyChar;
use tessera_primitives::input::key_action;

const PANEL_W: f32 = DEFAULT_MODAL_WIDTH;
const PANEL_PAD: f32 = DEFAULT_MODAL_PAD;
const TITLE_H: f32 = DEFAULT_TITLE_HEIGHT;
const BODY_LINE_H: f32 = 18.0;
const REMEMBER_GAP: f32 = 8.0;
const REMEMBER_H: f32 = 28.0;
const REMEMBER_BOX: f32 = 16.0;
const BUTTON_H: f32 = DEFAULT_BUTTON_HEIGHT;
const BUTTON_W: f32 = DEFAULT_BUTTON_WIDTH;
const GRANT_ANSWERS: [ConfirmAnswer; 4] = [
    ConfirmAnswer::Cancelled,
    ConfirmAnswer::AllowOnce,
    ConfirmAnswer::AllowSession,
    ConfirmAnswer::AllowAlways,
];

/// The resolved geometry of the panel for one frame.
#[derive(Debug, Clone, Copy)]
struct PromptLayout {
    panel: Rect,
    title: Rect,
    body: Rect,
    remember: Option<Rect>,
    cancel: Rect,
    accept: Rect,
    grant: [Rect; 4],
}

impl PromptLayout {
    fn for_display(
        display: (f32, f32),
        reserved: Reserved,
        body_lines: usize,
        has_remember: bool,
    ) -> PromptLayout {
        let left = reserved.left.max(0) as f32;
        let top = reserved.top.max(0) as f32;
        let usable_w = (display.0 - left - reserved.right.max(0) as f32).max(1.0);
        let usable_h = (display.1 - top - reserved.bottom.max(0) as f32).max(1.0);

        let panel_w = PANEL_W.min((usable_w - 32.0).max(240.0));
        let body_h = body_lines.max(1) as f32 * BODY_LINE_H;
        let remember_extra = if has_remember {
            REMEMBER_GAP + REMEMBER_H
        } else {
            0.0
        };
        let panel_h =
            PANEL_PAD + TITLE_H + 4.0 + body_h + remember_extra + 10.0 + BUTTON_H + PANEL_PAD;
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
        let body = Rect {
            x: inner_x,
            y: title.y + title.h + 4.0,
            w: inner_w,
            h: body_h,
        };
        let remember = has_remember.then_some(Rect {
            x: inner_x,
            y: body.y + body.h + REMEMBER_GAP,
            w: inner_w,
            h: REMEMBER_H,
        });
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
        let grant_w = ((inner_w - 3.0 * 8.0) / 4.0).floor();
        let grant = std::array::from_fn(|index| Rect {
            x: inner_x + index as f32 * (grant_w + 8.0),
            y: buttons_y,
            w: grant_w,
            h: BUTTON_H,
        });
        PromptLayout {
            panel,
            title,
            body,
            remember,
            cancel,
            accept,
            grant,
        }
    }
}

/// The confirmation chrome component. Inert until the runtime opens it
/// with [`ChromeCommand::StartConfirmPick`].
pub struct ConfirmPrompt {
    desktop_armed: bool,
    desktop_display: Option<(f32, f32)>,
    active: bool,
    title: String,
    body: String,
    accept_label: String,
    remember_label: Option<String>,
    remember_checked: bool,
    style: ConfirmPickStyle,
    modal_reserved: Reserved,
    /// The design snapshot the prompt paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`crate::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
}

impl ConfirmPrompt {
    pub fn new() -> ConfirmPrompt {
        ConfirmPrompt {
            desktop_armed: false,
            desktop_display: None,
            active: false,
            title: String::new(),
            body: String::new(),
            accept_label: "OK".to_string(),
            remember_label: None,
            remember_checked: false,
            style: ConfirmPickStyle::YesNo,
            modal_reserved: Reserved::default(),
            design: Design::dark(),
        }
    }

    /// Answer the dialog and close.
    fn answer(&mut self, answer: ConfirmAnswer, out: &mut ChromeEvents) {
        out.confirm_pick_answered = Some(answer);
        self.active = false;
    }

    fn yes_no_accept_answer(&self) -> ConfirmAnswer {
        if self.remember_label.is_some() && self.remember_checked {
            ConfirmAnswer::ConfirmedAndRemember
        } else {
            ConfirmAnswer::Confirmed
        }
    }

    fn start_confirm_pick(&mut self, params: ConfirmPickParams) {
        self.title = params.title;
        self.body = params.body;
        self.accept_label = params.accept_label.unwrap_or_else(|| "OK".to_string());
        self.remember_label = (params.style == ConfirmPickStyle::YesNo)
            .then_some(params.remember_label)
            .flatten();
        self.remember_checked = false;
        self.style = params.style;
        self.desktop_display = None;
        self.desktop_armed = false;
        self.active = true;
    }

    /// The body renders one label per line: optics-ui labels do not break on
    /// `\n`, so the panel height derives from the line count here.
    fn body_lines(&self) -> Vec<&str> {
        self.body.split('\n').collect()
    }

    fn layout(&self, display: (f32, f32)) -> PromptLayout {
        PromptLayout::for_display(
            display,
            self.modal_reserved,
            self.body_lines().len(),
            self.remember_label.is_some(),
        )
    }

    fn pointer_frame(
        &mut self,
        display: (f32, f32),
        cursor: (f32, f32),
        pressed: bool,
        released: bool,
        out: &mut ChromeEvents,
    ) {
        // Edges collected before the first layout (or a relayout) belong
        // to the previous UI, even if they land exactly on Allow.
        if self.style == ConfirmPickStyle::Desktop
            && self.desktop_display.replace(display) != Some(display)
        {
            self.desktop_armed = false;
            return;
        }
        if pressed {
            self.press_at(cursor.0, cursor.1, display, out);
        }
        if released {
            self.release_at(cursor.0, cursor.1, display, out);
        }
    }

    fn release_at(&mut self, x: f32, y: f32, display: (f32, f32), out: &mut ChromeEvents) {
        if std::mem::take(&mut self.desktop_armed)
            && self.active
            && contains(self.layout(display).accept, x, y)
        {
            self.answer(ConfirmAnswer::Confirmed, out);
        }
    }

    /// Handle one primary-button press at output-space `(x, y)`: answers on
    /// the style's buttons. Clicks outside the panel are ignored: consent
    /// must be a deliberate choice, never an accidental click.
    fn press_at(&mut self, x: f32, y: f32, display: (f32, f32), out: &mut ChromeEvents) {
        self.desktop_armed = false;
        let layout = self.layout(display);
        if !contains(layout.panel, x, y) {
            return;
        }
        match self.style {
            ConfirmPickStyle::YesNo | ConfirmPickStyle::Desktop => {
                if self.style == ConfirmPickStyle::YesNo
                    && layout.remember.is_some_and(|rect| contains(rect, x, y))
                {
                    self.remember_checked = !self.remember_checked;
                    out.scene_changed = true;
                } else if contains(layout.cancel, x, y) {
                    self.answer(ConfirmAnswer::Cancelled, out);
                } else if contains(layout.accept, x, y) {
                    if self.style == ConfirmPickStyle::Desktop {
                        self.desktop_armed = true;
                    } else {
                        self.answer(self.yes_no_accept_answer(), out);
                    }
                }
            }
            ConfirmPickStyle::Grant => {
                for (rect, answer) in layout.grant.iter().zip(GRANT_ANSWERS) {
                    if contains(*rect, x, y) {
                        self.answer(answer, out);
                        return;
                    }
                }
            }
        }
    }
}

impl Default for ConfirmPrompt {
    fn default() -> Self {
        ConfirmPrompt::new()
    }
}

impl Chrome for ConfirmPrompt {
    fn layer(&self) -> crate::ChromeLayer {
        crate::ChromeLayer::Modal
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &crate::WorkspaceSnapshot,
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
        let layout = self.layout(display);

        let original_theme = frame.theme();
        frame.set_theme(themes::application(&design));

        // The veil first, then the panel: the veil dims the desktop so the panel
        // reads as the only live surface, and the panel's own fill, hairline and
        // painted halo are the whole body. No compositor-side material exists.
        place_modal_veil(frame, display, &design, 1.0);
        place_modal_panel(frame, "tessera-confirm-prompt-panel", layout.panel, &design);

        let title = ellipsize(
            frame,
            &self.title,
            design.typography.headline,
            layout.title.w,
        );
        frame.place(
            "tessera-confirm-prompt-title",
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

        // One compact label per body line; empty lines stay as blank
        // spacing. Every line's left edge aligns with the title's.
        let lines = self.body_lines();
        for (index, line) in lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let line_rect = Rect {
                x: layout.body.x,
                y: layout.body.y + index as f32 * BODY_LINE_H,
                w: layout.body.w,
                h: BODY_LINE_H,
            };
            let line = ellipsize(frame, line, design.typography.label, line_rect.w);
            frame.place(
                &format!("tessera-confirm-prompt-body-{index}"),
                &materials::chrome_place(line_rect, materials::transparent()),
                |frame| {
                    frame
                        .row()
                        .with_opts(&stretch_top(line_rect))
                        .show(|frame| {
                            frame.label_with(
                                &line,
                                &optics_ui::LabelOpts {
                                    size: design.typography.label,
                                    ..Default::default()
                                },
                            );
                        });
                },
            );
        }

        if let (Some(remember_label), Some(remember_rect)) =
            (self.remember_label.as_deref(), layout.remember)
        {
            let hovered = contains(remember_rect, cursor.0, cursor.1);
            let row_bg = if hovered {
                design.colors.application_surface_hover
            } else {
                optics_ui::Color::rgba(0, 0, 0, 0)
            };
            frame.place(
                "tessera-confirm-prompt-remember",
                &materials::chrome_place(
                    remember_rect,
                    optics_ui::LayoutOpts {
                        bg: row_bg,
                        corner_radii: optics_ui::CornerRadii::uniform(design.radii.control),
                        padding: optics_ui::Insets::ZERO,
                        ..materials::surface_layout()
                    },
                ),
                |_| {},
            );
            let box_rect = Rect {
                x: remember_rect.x + 4.0,
                y: remember_rect.y + (remember_rect.h - REMEMBER_BOX) * 0.5,
                w: REMEMBER_BOX,
                h: REMEMBER_BOX,
            };
            let box_bg = if self.remember_checked {
                design.colors.application_accent
            } else {
                design.colors.card_surface
            };
            frame.place(
                "tessera-confirm-prompt-remember-box",
                &materials::chrome_place(
                    box_rect,
                    optics_ui::LayoutOpts {
                        bg: box_bg,
                        corner_radii: optics_ui::CornerRadii::uniform(4.0),
                        padding: optics_ui::Insets::ZERO,
                        ..materials::surface_layout()
                    },
                ),
                |frame| {
                    if self.remember_checked {
                        frame.centered(box_rect.w, box_rect.h, |frame| {
                            frame.label_with(
                                "✓",
                                &optics_ui::LabelOpts {
                                    size: design.typography.label,
                                    ..Default::default()
                                },
                            );
                        });
                    }
                },
            );
            let label_rect = Rect {
                x: box_rect.x + box_rect.w + 8.0,
                y: remember_rect.y,
                w: (remember_rect.w - (box_rect.w + 16.0)).max(1.0),
                h: remember_rect.h,
            };
            let label = ellipsize(frame, remember_label, design.typography.label, label_rect.w);
            frame.place(
                "tessera-confirm-prompt-remember-label",
                &materials::chrome_place(label_rect, materials::transparent()),
                |frame| {
                    frame.row().with_opts(&stretch(label_rect)).show(|frame| {
                        frame.label_with(
                            &label,
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
        }

        match self.style {
            ConfirmPickStyle::YesNo | ConfirmPickStyle::Desktop => {
                let cancel_hovered = contains(layout.cancel, cursor.0, cursor.1);
                let accept_hovered = contains(layout.accept, cursor.0, cursor.1);
                render_action_button(
                    frame,
                    "tessera-confirm-prompt-cancel",
                    layout.cancel,
                    "Cancel",
                    ActionButtonStyle::Subtle,
                    cancel_hovered,
                    &design,
                );
                render_action_button(
                    frame,
                    "tessera-confirm-prompt-accept",
                    layout.accept,
                    &self.accept_label,
                    ActionButtonStyle::Accented,
                    accept_hovered,
                    &design,
                );
            }
            ConfirmPickStyle::Grant => {
                render_grant_action_buttons(
                    frame,
                    "tessera-confirm-prompt",
                    &layout.grant,
                    cursor,
                    &design,
                );
            }
        }

        frame.set_theme(original_theme);

        self.pointer_frame(
            display,
            cursor,
            pressed,
            input.mouse_released(optics_ui::MouseButton::Left),
            out,
        );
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
        _workspaces: &crate::WorkspaceSnapshot,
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
            KeyAction::Enter => match self.style {
                ConfirmPickStyle::Desktop => {}
                ConfirmPickStyle::YesNo => self.answer(self.yes_no_accept_answer(), out),
                // The least persistent affirmative is the keyboard default.
                ConfirmPickStyle::Grant => self.answer(ConfirmAnswer::AllowOnce, out),
            },
            KeyAction::Escape => self.answer(ConfirmAnswer::Cancelled, out),
            _ if key.ch == Some(' ')
                && self.style == ConfirmPickStyle::YesNo
                && self.remember_label.is_some() =>
            {
                self.remember_checked = !self.remember_checked;
                out.scene_changed = true;
            }
            _ => {}
        }
    }

    fn command(&mut self, command: &ChromeCommand<'_>, out: &mut ChromeEvents) {
        match command {
            ChromeCommand::StartConfirmPick(params) => self.start_confirm_pick((**params).clone()),
            ChromeCommand::CancelConfirmPick if self.active => self.active = false,
            ChromeCommand::DismissModal if self.active => {
                self.answer(ConfirmAnswer::Cancelled, out);
            }
            _ => {}
        }
    }

    fn confirm_pick_active(&self) -> bool {
        self.active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> ConfirmPickParams {
        ConfirmPickParams {
            title: "Share personal information?".to_string(),
            body: "The application 'mail' wants your name and avatar.".to_string(),
            accept_label: Some("Share".to_string()),
            remember_label: None,
            style: ConfirmPickStyle::YesNo,
        }
    }

    fn grant_params() -> ConfirmPickParams {
        ConfirmPickParams {
            title: "Allow Codex to borrow a sensitive capability?".to_string(),
            body: "Close windows".to_string(),
            accept_label: None,
            remember_label: None,
            style: ConfirmPickStyle::Grant,
        }
    }

    fn enter() -> KeyChar {
        KeyChar {
            keysym: tessera_primitives::input::XKB_KEY_Return,
            ch: None,
            mods: tessera_primitives::input::Mods::NONE,
        }
    }

    fn escape() -> KeyChar {
        KeyChar {
            keysym: tessera_primitives::input::XKB_KEY_Escape,
            ch: None,
            mods: tessera_primitives::input::Mods::NONE,
        }
    }

    #[test]
    fn desktop_consent_ignores_opening_click_and_disarms_on_relayout() {
        let mut prompt = ConfirmPrompt::new();
        let mut out = ChromeEvents::default();
        let display = (1200., 800.);
        for _ in 0..2 {
            prompt.start_confirm_pick(ConfirmPickParams {
                style: ConfirmPickStyle::Desktop,
                ..params()
            });
            let button = prompt.layout(display).accept;
            let cursor = (button.x + 5., button.y + 5.);
            prompt.pointer_frame(display, cursor, true, true, &mut out);
            assert_eq!(out.confirm_pick_answered, None);
            prompt.pointer_frame(display, cursor, true, false, &mut out);
            prompt.pointer_frame((1202., 800.), cursor, false, true, &mut out);
            prompt.pointer_frame(display, cursor, false, true, &mut out);
            assert_eq!(out.confirm_pick_answered, None);
            prompt.pointer_frame(display, cursor, true, false, &mut out);
            prompt.pointer_frame(display, cursor, false, true, &mut out);
            assert_eq!(
                out.confirm_pick_answered.take(),
                Some(ConfirmAnswer::Confirmed)
            );
        }
    }

    #[test]
    fn desktop_consent_requires_a_complete_click_inside_allow() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(ConfirmPickParams {
            style: ConfirmPickStyle::Desktop,
            ..params()
        });
        let mut out = ChromeEvents::default();
        let display = (1200., 800.);
        let button = prompt.layout(display).accept;
        let (x, y) = (button.x + 5., button.y + 5.);
        prompt.key_char(&enter(), &mut out);
        prompt.release_at(x, y, display, &mut out);
        prompt.press_at(x, y, display, &mut out);
        prompt.release_at(0., 0., display, &mut out);
        prompt.press_at(x, y, display, &mut out);
        assert_eq!(out.confirm_pick_answered, None);
        prompt.release_at(x, y, display, &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::Confirmed));
    }

    #[test]
    fn enter_confirms() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(params());
        assert_eq!(prompt.accept_label, "Share");
        let mut out = ChromeEvents::default();
        prompt.key_char(&enter(), &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::Confirmed));
        assert!(!prompt.confirm_pick_active());
    }

    #[test]
    fn escape_declines() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(params());
        let mut out = ChromeEvents::default();
        prompt.key_char(&escape(), &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::Cancelled));
        assert!(!prompt.confirm_pick_active());
    }

    #[test]
    fn default_accept_label_is_ok() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(ConfirmPickParams {
            title: "t".to_string(),
            body: "b".to_string(),
            accept_label: None,
            remember_label: None,
            style: ConfirmPickStyle::YesNo,
        });
        assert_eq!(prompt.accept_label, "OK");
    }

    #[test]
    fn grant_enter_allows_once() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(grant_params());
        let mut out = ChromeEvents::default();
        prompt.key_char(&enter(), &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::AllowOnce));
        assert!(!prompt.confirm_pick_active());
    }

    #[test]
    fn grant_buttons_cover_all_four_persistences() {
        let display = (1280.0, 800.0);
        for (index, expected) in GRANT_ANSWERS.iter().enumerate() {
            let mut prompt = ConfirmPrompt::new();
            prompt.start_confirm_pick(grant_params());
            let rect = prompt.layout(display).grant[index];
            let mut out = ChromeEvents::default();
            prompt.press_at(rect.x + 4.0, rect.y + 4.0, display, &mut out);
            assert_eq!(out.confirm_pick_answered, Some(*expected), "button {index}");
            assert!(!prompt.confirm_pick_active());
        }
    }

    #[test]
    fn each_body_line_gets_its_own_row() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(grant_params());
        let one_line = prompt.layout((1280.0, 800.0));
        assert_eq!(one_line.body.h, BODY_LINE_H);

        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(ConfirmPickParams {
            body: "Close windows\n\nAllow once: just this time.\nAlways: remembered.".to_string(),
            ..grant_params()
        });
        let multi_line = prompt.layout((1280.0, 800.0));
        assert_eq!(multi_line.body.h, 4.0 * BODY_LINE_H);
        assert_eq!(multi_line.panel.h - one_line.panel.h, 3.0 * BODY_LINE_H);
    }

    #[test]
    fn grant_escape_denies() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(grant_params());
        let mut out = ChromeEvents::default();
        prompt.key_char(&escape(), &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::Cancelled));
    }

    #[test]
    fn grant_click_outside_keeps_the_prompt_open() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(grant_params());
        let mut out = ChromeEvents::default();
        prompt.press_at(4.0, 4.0, (1280.0, 800.0), &mut out);
        assert_eq!(out.confirm_pick_answered, None);
        assert!(prompt.confirm_pick_active());
    }

    #[test]
    fn the_panic_chord_command_cancels() {
        let mut prompt = ConfirmPrompt::new();
        prompt.start_confirm_pick(grant_params());
        let mut out = ChromeEvents::default();
        prompt.command(&ChromeCommand::DismissModal, &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::Cancelled));
        assert!(!prompt.confirm_pick_active());
    }

    #[test]
    fn the_active_panel_is_painted_not_material() {
        let mut chrome = ConfirmPrompt::new();
        let display = (1280.0, 800.0);
        assert!(!chrome.exclusive_presentation_active());

        chrome.start_confirm_pick(params());
        assert!(
            chrome.exclusive_presentation_active(),
            "a modal consent surface owns the chrome band while it is open"
        );
        // The panel body is a flat painted fill the component draws itself;
        // the compositor contributes no material, capture, or blur beneath it.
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
        let layout = chrome.layout(display);
        assert!(layout.panel.w > 0.0 && layout.panel.h > 0.0);
    }

    #[test]
    fn remember_checkbox_defaults_unchecked_and_toggles_explicitly() {
        let mut prompt = ConfirmPrompt::new();
        let display = (1280.0, 800.0);
        prompt.start_confirm_pick(ConfirmPickParams {
            remember_label: Some("Remember this choice".to_string()),
            ..params()
        });
        let layout = prompt.layout(display);
        let remember = layout.remember.expect("remember row laid out");

        // Confirming without toggling yields Confirmed (not ConfirmedAndRemember).
        let mut out = ChromeEvents::default();
        prompt.key_char(&enter(), &mut out);
        assert_eq!(out.confirm_pick_answered, Some(ConfirmAnswer::Confirmed));

        // Reopen: clicking the checkbox row opts in, then clicking Accept returns ConfirmedAndRemember.
        prompt.start_confirm_pick(ConfirmPickParams {
            remember_label: Some("Remember this choice".to_string()),
            ..params()
        });
        let mut out = ChromeEvents::default();
        prompt.press_at(
            remember.x + 12.0,
            remember.y + remember.h * 0.5,
            display,
            &mut out,
        );
        assert_eq!(out.confirm_pick_answered, None);
        assert!(prompt.confirm_pick_active());
        prompt.press_at(
            layout.accept.x + layout.accept.w * 0.5,
            layout.accept.y + layout.accept.h * 0.5,
            display,
            &mut out,
        );
        assert_eq!(
            out.confirm_pick_answered,
            Some(ConfirmAnswer::ConfirmedAndRemember)
        );

        // Space toggles the checkbox via keyboard.
        prompt.start_confirm_pick(ConfirmPickParams {
            remember_label: Some("Remember this choice".to_string()),
            ..params()
        });
        let mut out = ChromeEvents::default();
        prompt.key_char(
            &KeyChar {
                keysym: 0x0020,
                ch: Some(' '),
                mods: tessera_primitives::input::Mods::NONE,
            },
            &mut out,
        );
        prompt.key_char(&enter(), &mut out);
        assert_eq!(
            out.confirm_pick_answered,
            Some(ConfirmAnswer::ConfirmedAndRemember)
        );
    }
}
