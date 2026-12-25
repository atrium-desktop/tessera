//! The low-battery alert: a modal, centered panel raised by the compositor
//! itself when the battery crosses a configured `[battery] warn_at`
//! threshold. Like the user-consent prompts it owns the chrome band until
//! dismissed — full-screen scrim, own painted panel, exclusive
//! presentation, keyboard and pointer captured — but it is compositor-owned:
//! dismissal simply closes it, no answer travels back through
//! [`ChromeEvents`], and it never enters the notification queue (a battery
//! warning must not be DND-suppressible).
//!
//! [`BatteryAlert::start`] opens or updates the panel;
//! [`BatteryAlert::cancel`] closes it without a reply.

use optics_ui::{Color, Frame, Input, LayoutOpts, Rect};

use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_shell::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, Localizer, Reserved, ellipsize,
};
use tessera_shell::widgets::dialog::ActionButtonStyle;
use tessera_shell::widgets::dialog::DEFAULT_BUTTON_HEIGHT;
use tessera_shell::widgets::dialog::DEFAULT_BUTTON_WIDTH;
use tessera_shell::widgets::dialog::DEFAULT_MODAL_PAD;
use tessera_shell::widgets::dialog::DEFAULT_TITLE_HEIGHT;
use tessera_shell::widgets::dialog::render_action_button;
use tessera_shell::widgets::dialog::{place_modal_panel, place_modal_veil};
use tessera_shell::widgets::geom::contains;
use tessera_shell::widgets::geom::stretch;
use tessera_shell::widgets::geom::stretch_top;

/// A low-battery barrier: the one battery surface that stops the session (ADR-0214).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryAlertParams {
    /// Charge level shown in the panel, in percent.
    pub percent: u8,
    /// The lowest configured threshold fired: uses critical wording and red fill.
    pub critical: bool,
}
use tessera_design::{Design, materials, themes};
use tessera_desktop::window::Window;
use tessera_primitives::input::KeyAction;
use tessera_primitives::input::KeyChar;
use tessera_primitives::input::key_action;

const PANEL_W: f32 = 400.0;
const PANEL_PAD: f32 = DEFAULT_MODAL_PAD;
const GAUGE_H: f32 = 40.0;
const GLYPH_W: f32 = 64.0;
const GLYPH_H: f32 = 30.0;
const GLYPH_NUB_W: f32 = 4.0;
const TITLE_H: f32 = DEFAULT_TITLE_HEIGHT;
const BODY_H: f32 = 20.0;
const BUTTON_H: f32 = DEFAULT_BUTTON_HEIGHT;
const BUTTON_W: f32 = DEFAULT_BUTTON_WIDTH;

/// The resolved geometry of the panel for one frame.
#[derive(Debug, Clone, Copy)]
struct AlertLayout {
    panel: Rect,
    glyph: Rect,
    percent: Rect,
    title: Rect,
    body: Rect,
    ok: Rect,
}

impl AlertLayout {
    fn for_display(display: (f32, f32), reserved: Reserved) -> AlertLayout {
        let left = reserved.left.max(0) as f32;
        let top = reserved.top.max(0) as f32;
        let usable_w = (display.0 - left - reserved.right.max(0) as f32).max(1.0);
        let usable_h = (display.1 - top - reserved.bottom.max(0) as f32).max(1.0);

        let panel_w = PANEL_W.min((usable_w - 32.0).max(240.0));
        let panel_h =
            PANEL_PAD + GAUGE_H + 4.0 + TITLE_H + 4.0 + BODY_H + 10.0 + BUTTON_H + PANEL_PAD;
        let panel = Rect {
            x: left + ((usable_w - panel_w) * 0.5).max(0.0),
            y: top + ((usable_h - panel_h) * 0.5).max(0.0),
            w: panel_w,
            h: panel_h,
        };

        let inner_x = panel.x + PANEL_PAD;
        let inner_w = panel.w - 2.0 * PANEL_PAD;
        let glyph = Rect {
            x: inner_x,
            y: panel.y + PANEL_PAD,
            w: GLYPH_W + 2.0 + GLYPH_NUB_W,
            h: GAUGE_H,
        };
        let percent = Rect {
            x: glyph.x + glyph.w + 12.0,
            y: glyph.y,
            w: (inner_x + inner_w - glyph.x - glyph.w - 12.0).max(0.0),
            h: GAUGE_H,
        };
        let title = Rect {
            x: inner_x,
            y: glyph.y + GAUGE_H + 4.0,
            w: inner_w,
            h: TITLE_H,
        };
        let body = Rect {
            x: inner_x,
            y: title.y + title.h + 4.0,
            w: inner_w,
            h: BODY_H,
        };
        let ok = Rect {
            x: panel.x + panel.w - PANEL_PAD - BUTTON_W,
            y: panel.y + panel.h - PANEL_PAD - BUTTON_H,
            w: BUTTON_W,
            h: BUTTON_H,
        };
        AlertLayout {
            panel,
            glyph,
            percent,
            title,
            body,
            ok,
        }
    }
}

/// The battery-alert chrome component. Inert until the runtime opens it with
/// [`BatteryAlert::start`].
pub struct BatteryAlert {
    active: bool,
    percent: u8,
    critical: bool,
    modal_reserved: Reserved,
    /// The design snapshot the alert paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`tessera_shell::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
}

impl BatteryAlert {
    pub fn new() -> BatteryAlert {
        BatteryAlert {
            active: false,
            percent: 0,
            critical: false,
            modal_reserved: Reserved::default(),
            design: Design::dark(),
        }
    }

    /// Open or update the low-battery alert barrier.
    pub fn start(&mut self, params: BatteryAlertParams) {
        self.percent = params.percent;
        self.critical = params.critical;
        self.active = true;
    }

    /// Force-close the low-battery alert.
    pub fn cancel(&mut self) {
        self.active = false;
    }

    /// Whether the low-battery alert is currently open.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Dismiss the alert. Fire-and-forget: no answer travels back.
    fn dismiss(&mut self) {
        self.active = false;
    }

    /// Handle one primary-button press at output-space `(x, y)`: dismisses
    /// on the OK button. Clicks anywhere else — including the scrim — are
    /// ignored: a low-battery warning must leave through a deliberate
    /// action, never through an accidental click.
    fn press_at(&mut self, x: f32, y: f32, display: (f32, f32)) {
        let layout = AlertLayout::for_display(display, self.modal_reserved);
        if contains(layout.ok, x, y) {
            self.dismiss();
        }
    }
}

impl Default for BatteryAlert {
    fn default() -> Self {
        BatteryAlert::new()
    }
}

impl Chrome for BatteryAlert {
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
        _out: &mut ChromeEvents,
    ) {
        if !self.active {
            return;
        }
        let display = input.display_size();
        let cursor = input.cursor();
        let pressed = input.mouse_pressed(optics_ui::MouseButton::Left);
        let design = self.design;
        let layout = AlertLayout::for_display(display, self.modal_reserved);

        let original_theme = frame.theme();
        frame.set_theme(themes::application(&design));

        // The veil first, then the panel: the veil dims the desktop so the panel
        // reads as the only live surface, and the panel's own fill, hairline and
        // painted halo are the whole body. No compositor-side material exists.
        place_modal_veil(frame, display, &design, 1.0);
        place_modal_panel(frame, "tessera-battery-alert-panel", layout.panel, &design);

        // The gauge: a rounded outline with a charge-proportional fill and
        // the battery's terminal nub. The fill carries the meaning: accent
        // for a plain warning, the shared critical red when critical.
        let fill_color = if self.critical {
            design.colors.critical
        } else {
            design.colors.application_accent
        };
        let outline = Rect {
            x: layout.glyph.x,
            y: layout.glyph.y + (layout.glyph.h - GLYPH_H) * 0.5,
            w: GLYPH_W,
            h: GLYPH_H,
        };
        frame.place(
            "tessera-battery-alert-glyph-outline",
            &materials::chrome_place(
                outline,
                LayoutOpts {
                    bg: Color::TRANSPARENT,
                    border: design.colors.application_text,
                    border_width: 2.0,
                    corner_radii: optics_ui::CornerRadii::uniform(6.0),
                    padding: optics_ui::Insets::ZERO,
                    ..materials::surface_layout()
                },
            ),
            |_| {},
        );
        let charge = (f32::from(self.percent) / 100.0).clamp(0.0, 1.0);
        frame.place(
            "tessera-battery-alert-glyph-fill",
            &materials::chrome_place(
                Rect {
                    x: outline.x + 4.0,
                    y: outline.y + 4.0,
                    w: ((GLYPH_W - 8.0) * charge).max(0.0),
                    h: GLYPH_H - 8.0,
                },
                LayoutOpts {
                    bg: fill_color,
                    corner_radii: optics_ui::CornerRadii::uniform(3.0),
                    padding: optics_ui::Insets::ZERO,
                    ..materials::surface_layout()
                },
            ),
            |_| {},
        );
        frame.place(
            "tessera-battery-alert-glyph-nub",
            &materials::chrome_place(
                Rect {
                    x: outline.x + GLYPH_W + 2.0,
                    y: outline.y + (GLYPH_H - 10.0) * 0.5,
                    w: GLYPH_NUB_W,
                    h: 10.0,
                },
                LayoutOpts {
                    bg: design.colors.application_text,
                    corner_radii: optics_ui::CornerRadii::uniform(2.0),
                    padding: optics_ui::Insets::ZERO,
                    ..materials::surface_layout()
                },
            ),
            |_| {},
        );

        let percent = format!("{}%", self.percent);
        frame.place(
            "tessera-battery-alert-percent",
            &materials::chrome_place(layout.percent, materials::transparent()),
            |frame| {
                frame
                    .row()
                    .with_opts(&stretch(layout.percent))
                    .show(|frame| {
                        frame.label_with(
                            &percent,
                            &optics_ui::LabelOpts {
                                size: design.typography.hero,
                                ..Default::default()
                            },
                        );
                    });
            },
        );

        let title = if self.critical {
            "Battery critically low"
        } else {
            "Battery low"
        };
        let title = ellipsize(
            frame,
            title,
            design.typography.headline,
            (layout.title.w - frame.theme().padding() * 2.0).max(0.0),
        );
        frame.place(
            "tessera-battery-alert-title",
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

        let body = if self.critical {
            "Connect a charger immediately."
        } else {
            "Connect a charger."
        };
        let body = ellipsize(frame, body, design.typography.label, layout.body.w);
        frame.place(
            "tessera-battery-alert-body",
            &materials::chrome_place(layout.body, materials::transparent()),
            |frame| {
                frame
                    .row()
                    .with_opts(&stretch_top(layout.body))
                    .show(|frame| {
                        frame.label_with(
                            &body,
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                    });
            },
        );

        render_action_button(
            frame,
            "tessera-battery-alert-ok",
            layout.ok,
            "OK",
            ActionButtonStyle::Accented,
            contains(layout.ok, cursor.0, cursor.1),
            &design,
        );

        frame.set_theme(original_theme);

        if pressed {
            self.press_at(cursor.0, cursor.1, display);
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

    fn input_region(
        &self,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Vec<Rect> {
        tessera_shell::component::full_output_region(self.active, display)
    }

    fn modal_active(&self) -> bool {
        self.active
    }

    // A battery warning owns the complete chrome band: the Dock, HUD, and
    // toasts stay suppressed until the alert is dismissed.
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

    fn key_char(&mut self, key: &KeyChar, _out: &mut ChromeEvents) {
        if !self.active {
            return;
        }
        match key_action(key.keysym, key.ch) {
            KeyAction::Enter | KeyAction::Escape => self.dismiss(),
            _ => {}
        }
    }

    fn command(&mut self, command: ChromeCommand, _out: &mut ChromeEvents) {
        if matches!(command, ChromeCommand::DismissModal) && self.active {
            self.dismiss();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> BatteryAlertParams {
        BatteryAlertParams {
            percent: 20,
            critical: false,
        }
    }

    fn key(keysym: u32) -> KeyChar {
        KeyChar {
            keysym,
            ch: None,
            mods: tessera_primitives::input::Mods::NONE,
        }
    }

    #[test]
    fn start_populates_the_panel() {
        let mut alert = BatteryAlert::new();
        assert!(!alert.is_active());
        alert.start(BatteryAlertParams {
            percent: 5,
            critical: true,
        });
        assert!(alert.is_active());
        assert_eq!(alert.percent, 5);
        assert!(alert.critical);
    }

    #[test]
    fn enter_dismisses() {
        let mut alert = BatteryAlert::new();
        alert.start(params());
        alert.key_char(
            &key(tessera_primitives::input::XKB_KEY_Return),
            &mut ChromeEvents::default(),
        );
        assert!(!alert.is_active());
    }

    #[test]
    fn escape_dismisses() {
        let mut alert = BatteryAlert::new();
        alert.start(params());
        alert.key_char(
            &key(tessera_primitives::input::XKB_KEY_Escape),
            &mut ChromeEvents::default(),
        );
        assert!(!alert.is_active());
    }

    #[test]
    fn clicking_ok_dismisses() {
        let mut alert = BatteryAlert::new();
        alert.start(params());
        let display = (1280.0, 800.0);
        let ok = AlertLayout::for_display(display, Reserved::default()).ok;
        alert.press_at(ok.x + 4.0, ok.y + 4.0, display);
        assert!(!alert.is_active());
    }

    #[test]
    fn clicking_outside_keeps_the_alert() {
        let mut alert = BatteryAlert::new();
        alert.start(params());
        alert.press_at(4.0, 4.0, (1280.0, 800.0));
        assert!(alert.is_active());
    }

    #[test]
    fn the_panic_chord_command_dismisses() {
        let mut alert = BatteryAlert::new();
        alert.start(params());
        alert.command(ChromeCommand::DismissModal, &mut ChromeEvents::default());
        assert!(!alert.is_active());
    }

    #[test]
    fn clicking_the_panel_body_keeps_the_alert() {
        let mut alert = BatteryAlert::new();
        alert.start(params());
        let display = (1280.0, 800.0);
        let layout = AlertLayout::for_display(display, Reserved::default());
        alert.press_at(layout.title.x + 4.0, layout.title.y + 4.0, display);
        assert!(alert.is_active());
    }

    #[test]
    fn the_active_panel_is_painted_not_material() {
        let mut chrome = BatteryAlert::new();
        let display = (1280.0, 800.0);
        assert!(!chrome.exclusive_presentation_active());

        chrome.start(params());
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
        let layout = AlertLayout::for_display(display, Reserved::default());
        assert!(layout.panel.w > 0.0 && layout.panel.h > 0.0);
    }

    #[test]
    fn battery_alert_input_region_covers_its_capture() {
        let mut alert = BatteryAlert::new();
        let display = (1280.0, 800.0);
        tessera_shell_preview::testing::assert_input_region_covers_capture(&alert, display);
        assert!(
            alert
                .input_region(
                    display,
                    &[],
                    &WorkspaceSnapshot {
                        outputs: Vec::new()
                    }
                )
                .is_empty()
        );
        alert.start(BatteryAlertParams {
            percent: 4,
            critical: true,
        });
        assert!(alert.modal_active());
        tessera_shell_preview::testing::assert_input_region_covers_capture(&alert, display);
    }

    #[test]
    fn battery_alert_converges_to_zero_composition_and_idle() {
        let display = (1920.0, 1080.0);
        let center = (960.0, 540.0);
        let dt = 1.0 / 60.0;
        let mut shell = tessera_shell::Shell::headless().unwrap();
        shell.add(Box::new(BatteryAlert::new()));
        shell.with_component_mut::<BatteryAlert, _>(|a| {
            a.start(BatteryAlertParams {
                percent: 4,
                critical: true,
            })
        });
        shell.prepare_frame(&tessera_shell_preview::testing::input_at(
            display, dt, center,
        ));
        assert!(
            shell.requires_composition(),
            "BatteryAlert should be visible"
        );
        shell.with_component_mut::<BatteryAlert, _>(BatteryAlert::cancel);
        tessera_shell_preview::testing::assert_converges_to_idle(
            "BatteryAlert",
            &mut shell,
            display,
            center,
            dt,
            60,
        );
    }
}
