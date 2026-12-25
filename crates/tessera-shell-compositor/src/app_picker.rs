//! The user-consent application picker: a modal, centered panel listing the
//! candidate applications of one `PickApp` IPC request (the AppChooser
//! portal's compositor side).
//!
//! [`AppPicker::start`] opens the
//! panel, and the user's confirm or cancel is drained through
//! [`AppPicker::take_confirmed`] / [`AppPicker::take_cancelled`].
//! Ordinary modal chrome over the live scene: no freeze, no screen-content
//! capture. Candidate names and icons resolve against the shell's pushed
//! [`AppCatalog`] snapshot at render time, so catalog updates apply to an
//! open panel.

use std::time::{Duration, Instant};

use optics_ui::{Color, Frame, Input, LayoutOpts, Rect};

use crate::types::AppPickParams;
use tessera_design::{Design, materials, themes};
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::input::KeyAction;
use tessera_primitives::input::KeyChar;
use tessera_primitives::input::key_action;
use tessera_shell::component::{
    AppCatalog, Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, Localizer, Reserved, ellipsize,
};
use tessera_shell::widgets::dialog::ActionButtonStyle;
use tessera_shell::widgets::dialog::DEFAULT_BUTTON_HEIGHT;
use tessera_shell::widgets::dialog::DEFAULT_MODAL_PAD;
use tessera_shell::widgets::dialog::DEFAULT_TITLE_HEIGHT;
use tessera_shell::widgets::dialog::render_action_button;
use tessera_shell::widgets::dialog::{place_modal_panel, place_modal_veil};
use tessera_shell::widgets::geom::contains;
use tessera_shell::widgets::geom::stretch;
use tessera_shell::widgets::picker::DEFAULT_DOUBLE_CLICK_TIMEOUT;
use tessera_shell::widgets::picker::DEFAULT_PICKER_ROW_HEIGHT;
use tessera_shell::widgets::picker::DEFAULT_WHEEL_SCROLL_ROWS;

const PANEL_W: f32 = 440.0;
const PANEL_PAD: f32 = DEFAULT_MODAL_PAD;
const TITLE_H: f32 = DEFAULT_TITLE_HEIGHT;
const SUBJECT_H: f32 = 18.0;
const ROW_H: f32 = DEFAULT_PICKER_ROW_HEIGHT;
const ICON: f32 = 20.0;
const VISIBLE_ROWS: usize = 8;
const BUTTON_H: f32 = DEFAULT_BUTTON_HEIGHT;
const BUTTON_W: f32 = 88.0;
/// Two presses on the same row within this window count as a double-click.
const DOUBLE_CLICK: Duration = DEFAULT_DOUBLE_CLICK_TIMEOUT;
/// Rows scrolled per wheel detent over the list.
const WHEEL_ROWS: f32 = DEFAULT_WHEEL_SCROLL_ROWS;
/// Damage-bearing frames the vacated modal keeps naming after it closes
/// (ADR-0227). The picker has no exit animation: without this window the frame
/// that removes the veil and panel repaints only the acquired swapchain image,
/// and the other images flash the closed picker back as the ring rotates.
const RETIRE_FRAMES: u8 = 4;

/// One candidate row: the requested id plus its catalog-resolved display
/// name (the id stem when the catalog has no entry for it).
#[derive(Debug, Clone)]
struct Row {
    id: String,
    name: String,
}

/// The resolved geometry of the panel for one frame.
#[derive(Debug, Clone, Copy)]
struct PickerLayout {
    panel: Rect,
    title: Rect,
    subject: Option<Rect>,
    list: Rect,
    cancel: Rect,
    accept: Rect,
    visible_rows: usize,
}

impl PickerLayout {
    fn for_display(display: (f32, f32), reserved: Reserved, has_subject: bool) -> PickerLayout {
        let left = reserved.left.max(0) as f32;
        let top = reserved.top.max(0) as f32;
        let usable_w = (display.0 - left - reserved.right.max(0) as f32).max(1.0);
        let usable_h = (display.1 - top - reserved.bottom.max(0) as f32).max(1.0);

        let panel_w = PANEL_W.min((usable_w - 32.0).max(240.0));
        let subject_block = if has_subject { SUBJECT_H + 4.0 } else { 0.0 };
        let fixed = PANEL_PAD + TITLE_H + subject_block + 10.0 + 10.0 + BUTTON_H + PANEL_PAD;
        let max_h = (usable_h - 32.0).max(160.0);
        let visible_rows =
            (((max_h - fixed).max(ROW_H) / ROW_H).floor() as usize).clamp(1, VISIBLE_ROWS);
        let list_h = visible_rows as f32 * ROW_H;
        let panel_h = fixed + list_h;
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
        let subject = has_subject.then_some(Rect {
            x: inner_x,
            y: title.y + title.h + 4.0,
            w: inner_w,
            h: SUBJECT_H,
        });
        let list_y = subject.map(|r| r.y + r.h).unwrap_or(title.y + title.h) + 10.0;
        let list = Rect {
            x: inner_x,
            y: list_y,
            w: inner_w,
            h: list_h,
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
        PickerLayout {
            panel,
            title,
            subject,
            list,
            cancel,
            accept,
            visible_rows,
        }
    }
}

/// The app-picker chrome component. Inert until the runtime opens it with
/// [`AppPicker::start`].
pub struct AppPicker {
    active: bool,
    rows: Vec<Row>,
    subject: Option<String>,
    selected: usize,
    scroll_row: usize,
    wheel: f32,
    last_click: Option<(usize, Instant)>,
    visible_rows: usize,
    modal_reserved: Reserved,
    catalog: AppCatalog,
    /// The design snapshot the picker paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`tessera_shell::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
    /// Damage-only frames remaining after the panel closes. The picker is a
    /// full-output veil, so every retirement frame is a full-output repaint.
    retire_frames: u8,
    pending_confirmed: Option<String>,
    pending_cancelled: bool,
}

impl AppPicker {
    pub fn new() -> AppPicker {
        AppPicker {
            active: false,
            rows: Vec::new(),
            subject: None,
            selected: 0,
            scroll_row: 0,
            wheel: 0.0,
            last_click: None,
            visible_rows: VISIBLE_ROWS,
            modal_reserved: Reserved::default(),
            catalog: AppCatalog::default(),
            design: Design::dark(),
            retire_frames: 0,
            pending_confirmed: None,
            pending_cancelled: false,
        }
    }

    /// Open the user-consent application picker.
    pub fn start(&mut self, params: AppPickParams) {
        self.start_app_pick(params);
    }

    /// Force-close the app picker without emitting a reply.
    pub fn force_cancel(&mut self) {
        if self.active {
            self.close();
        }
    }

    /// Whether the app picker is currently open.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Drain the desktop file id confirmed this frame, if any.
    pub fn take_confirmed(&mut self) -> Option<String> {
        self.pending_confirmed.take()
    }

    /// Drain whether the user dismissed the picker without confirming.
    pub fn take_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.pending_cancelled)
    }

    /// Confirm the highlighted candidate and close.
    fn confirm(&mut self, _out: &mut ChromeEvents) {
        if let Some(row) = self.rows.get(self.selected) {
            self.pending_confirmed = Some(row.id.clone());
        } else {
            self.pending_cancelled = true;
        }
        self.close();
    }

    /// Emit a cancellation and close.
    fn cancel(&mut self, _out: &mut ChromeEvents) {
        self.pending_cancelled = true;
        self.close();
    }

    fn close(&mut self) {
        if self.active {
            // Even an abrupt close must own its vacated pixels for longer than
            // the one frame that happened to be on screen (ADR-0227). The
            // pre-pass decrements before damage is read, so arm one extra tick
            // to leave `RETIRE_FRAMES` damage-bearing frames.
            self.retire_frames = RETIRE_FRAMES + 1;
        }
        self.active = false;
        self.rows = Vec::new();
        self.last_click = None;
    }

    fn start_app_pick(&mut self, params: AppPickParams) {
        self.retire_frames = 0;
        self.rows = params
            .choices
            .into_iter()
            .map(|id| {
                let name = Self::resolve(&self.catalog, &id)
                    .map(|entry| entry.name.clone())
                    .unwrap_or_else(|| id.strip_suffix(".desktop").unwrap_or(&id).to_string());
                Row { id, name }
            })
            .collect();
        self.selected = params
            .last_choice
            .as_deref()
            .and_then(|last| self.rows.iter().position(|row| row.id == last))
            .unwrap_or(0);
        self.subject = params.subject;
        self.scroll_row = 0;
        self.wheel = 0.0;
        self.last_click = None;
        self.follow_selection();
        self.active = !self.rows.is_empty();
    }

    #[cfg(test)]
    fn update_app_catalog(&mut self, catalog: &AppCatalog) {
        <Self as Chrome>::update(self, ChromeUpdate::AppCatalog(catalog));
    }

    /// Keep the highlighted row inside the list's scroll window after
    /// keyboard motion.
    fn follow_selection(&mut self) {
        if self.selected < self.scroll_row {
            self.scroll_row = self.selected;
        } else if self.selected >= self.scroll_row + self.visible_rows {
            self.scroll_row = self.selected + 1 - self.visible_rows;
        }
    }

    /// The catalog entry for one candidate id: exact desktop-id match, then
    /// a StartupWMClass match (requesters sometimes hand over wm classes).
    fn resolve<'c>(catalog: &'c AppCatalog, id: &str) -> Option<&'c tessera_desktop::app::Entry> {
        catalog
            .apps
            .iter()
            .find(|entry| entry.id == id)
            .or_else(|| {
                catalog
                    .apps
                    .iter()
                    .find(|entry| entry.startup_wm_class.as_deref() == Some(id))
            })
    }

    /// The icon texture for one row, mirroring the launcher's lookup chain:
    /// lowercase id, StartupWMClass, then the declared icon name.
    fn icon(&self, row: &Row) -> Option<*mut std::ffi::c_void> {
        let get = |key: &str| self.catalog.icons.get(&key.to_lowercase());
        get(&row.id)
            .or_else(|| get(row.id.strip_suffix(".desktop").unwrap_or(&row.id)))
            .or_else(|| {
                Self::resolve(&self.catalog, &row.id)
                    .and_then(|entry| entry.icon.as_deref())
                    .and_then(get)
            })
            .or_else(|| self.catalog.icons.default_icon())
    }
}

impl Default for AppPicker {
    fn default() -> Self {
        AppPicker::new()
    }
}

impl Chrome for AppPicker {
    fn layer(&self) -> tessera_shell::ChromeLayer {
        tessera_shell::ChromeLayer::Modal
    }

    fn prepare_frame(
        &mut self,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) {
        if !self.active && self.retire_frames > 0 {
            self.retire_frames -= 1;
        }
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
        let layout =
            PickerLayout::for_display(display, self.modal_reserved, self.subject.is_some());
        self.visible_rows = layout.visible_rows;

        let original_theme = frame.theme();
        frame.set_theme(themes::application(&design));

        // The veil first, then the panel: the veil dims the desktop so the panel
        // reads as the only live surface, and the panel's own fill, hairline and
        // painted halo are the whole body. No compositor-side material exists.
        place_modal_veil(frame, display, &design, 1.0);
        place_modal_panel(frame, "tessera-app-picker-panel", layout.panel, &design);

        frame.place(
            "tessera-app-picker-title",
            &materials::chrome_place(layout.title, materials::transparent()),
            |frame| {
                frame.row().with_opts(&stretch(layout.title)).show(|frame| {
                    frame.label_with(
                        "Choose Application",
                        &optics_ui::LabelOpts {
                            size: design.typography.headline,
                            ..Default::default()
                        },
                    );
                });
            },
        );

        if let Some(subject_rect) = layout.subject {
            let subject = ellipsize(
                frame,
                self.subject.as_deref().unwrap_or_default(),
                design.typography.label,
                subject_rect.w,
            );
            frame.place(
                "tessera-app-picker-subject",
                &materials::chrome_place(subject_rect, materials::transparent()),
                |frame| {
                    frame.row().with_opts(&stretch(subject_rect)).show(|frame| {
                        frame.label_with(
                            &subject,
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
        }

        // The candidate list: a sliding window over the rows.
        let max_scroll = self.rows.len().saturating_sub(layout.visible_rows);
        self.scroll_row = self.scroll_row.min(max_scroll);
        let mut clicked_row = None;
        for pos in 0..layout.visible_rows {
            let row_index = self.scroll_row + pos;
            if row_index >= self.rows.len() {
                break;
            }
            let rect = Rect {
                x: layout.list.x,
                y: layout.list.y + pos as f32 * ROW_H,
                w: layout.list.w,
                h: ROW_H,
            };
            let hovered = contains(rect, cursor.0, cursor.1);
            if pressed && hovered {
                clicked_row = Some(row_index);
            }
            let selected = self.selected == row_index;
            let row = &self.rows[row_index];
            let icon = self.icon(row);
            let row_name = ellipsize(
                frame,
                &row.name,
                design.typography.body,
                (rect.w - 48.0).max(0.0),
            );
            // Selection is the panel's single optical focus (declared in
            // `bodies`); the painted placement is only the
            // shared neutral fallback wash, never a structural accent fill.
            let mut material = if selected {
                materials::selection(&design, true)
            } else if hovered {
                materials::selection(&design, false)
            } else {
                LayoutOpts {
                    bg: Color::TRANSPARENT,
                    ..materials::surface_layout()
                }
            };
            material.corner_radii = optics_ui::CornerRadii::uniform(design.radii.menu_item);
            material.padding = optics_ui::Insets::ZERO;
            let id = format!("tessera-app-picker-row-{pos}");
            frame.place(&id, &materials::chrome_place(rect, material), |frame| {
                frame.row().with_opts(&stretch(rect)).show(|frame| {
                    frame.spacer(10.0);
                    frame.centered(ICON, ROW_H, |frame| match icon {
                        Some(pointer) => unsafe {
                            frame.image(
                                pointer as *mut optics_ui::sys::optics_gfx_image,
                                ICON,
                                ICON,
                            );
                        },
                        None => {
                            frame.spacer(0.0);
                        }
                    });
                    frame.spacer(8.0);
                    frame.label_with(
                        &row_name,
                        &optics_ui::LabelOpts {
                            size: design.typography.body,
                            ..Default::default()
                        },
                    );
                });
            });
        }

        if self.rows.is_empty() {
            frame.place(
                "tessera-app-picker-empty",
                &materials::chrome_place(layout.list, materials::transparent()),
                |frame| {
                    frame.centered(layout.list.w, layout.list.h, |frame| {
                        frame.label_with(
                            "No applications",
                            &optics_ui::LabelOpts {
                                size: design.typography.body,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
        }

        let cancel_hovered = contains(layout.cancel, cursor.0, cursor.1);
        let accept_hovered = contains(layout.accept, cursor.0, cursor.1);
        let clicked_cancel = pressed && cancel_hovered;
        let clicked_accept = pressed && accept_hovered;
        render_action_button(
            frame,
            "tessera-app-picker-cancel",
            layout.cancel,
            "Cancel",
            ActionButtonStyle::Subtle,
            cancel_hovered,
            &design,
        );
        render_action_button(
            frame,
            "tessera-app-picker-accept",
            layout.accept,
            "Open",
            ActionButtonStyle::Accented,
            accept_hovered,
            &design,
        );

        frame.set_theme(original_theme);

        // Clicks outside the panel are ignored: consent must be a deliberate
        // choice, never an accidental click.
        if clicked_cancel {
            self.cancel(out);
            return;
        }
        if clicked_accept {
            self.confirm(out);
            return;
        }
        if let Some(row_index) = clicked_row {
            let now = Instant::now();
            let double = self.last_click.is_some_and(|(prev, at)| {
                prev == row_index && now.duration_since(at) <= DOUBLE_CLICK
            });
            self.last_click = Some((row_index, now));
            self.selected = row_index;
            if double {
                self.last_click = None;
                self.confirm(out);
                return;
            }
        }

        // Shell input carries optics-ui-convention scroll deltas: scrolling down
        // is negative. Negate so wheel-down advances the list downward.
        let (_, scroll_y) = input.scroll();
        let (_, scroll_pixels_y) = input.scroll_pixels();
        let wheel = -(scroll_y * WHEEL_ROWS + scroll_pixels_y / ROW_H);
        if contains(layout.list, cursor.0, cursor.1) && wheel != 0.0 {
            self.wheel += wheel;
            let steps = self.wheel.trunc() as i32;
            self.wheel -= steps as f32;
            if steps != 0 {
                self.scroll_row =
                    (self.scroll_row as i32 + steps).clamp(0, max_scroll as i32) as usize;
            }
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

    fn damage_pending(&self) -> bool {
        self.retire_frames > 0
    }

    /// The veil covers every output pixel, so the retired picker's footprint is
    /// the whole output. It is still bounded in time: four frames, one more
    /// than the deepest supported rotation.
    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        if self.retire_frames > 0 {
            return Some(vec![Rect {
                x: 0.0,
                y: 0.0,
                w: display.0.max(1.0),
                h: display.1.max(1.0),
            }]);
        }
        if self.active { None } else { Some(Vec::new()) }
    }

    fn requires_composition(&self) -> bool {
        self.active || self.retire_frames > 0
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::ModalReserved(reserved) => self.modal_reserved = reserved,
            ChromeUpdate::AppCatalog(catalog) => self.catalog = catalog.clone(),
            ChromeUpdate::Appearance(design) => self.design = *design,
            _ => {}
        }
    }

    fn key_char(&mut self, key: &KeyChar, out: &mut ChromeEvents) {
        if !self.active {
            return;
        }
        match key_action(key.keysym, key.ch) {
            KeyAction::Up => {
                if !self.rows.is_empty() {
                    self.selected = self.selected.checked_sub(1).unwrap_or(self.rows.len() - 1);
                }
                self.follow_selection();
            }
            KeyAction::Down => {
                if !self.rows.is_empty() {
                    self.selected = (self.selected + 1) % self.rows.len();
                }
                self.follow_selection();
            }
            KeyAction::Enter => self.confirm(out),
            KeyAction::Escape => self.cancel(out),
            _ => {}
        }
    }

    fn uses_app_catalog(&self) -> bool {
        self.active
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

    fn picker_with_catalog() -> AppPicker {
        let mut picker = AppPicker::new();
        let mut catalog = AppCatalog::default();
        catalog.apps.push(tessera_desktop::app::Entry {
            id: "firefox.desktop".to_string(),
            name: "Firefox".to_string(),
            ..tessera_desktop::app::Entry::default()
        });
        catalog.apps.push(tessera_desktop::app::Entry {
            id: "org.example.Editor.desktop".to_string(),
            name: "Example Editor".to_string(),
            startup_wm_class: Some("example-editor".to_string()),
            ..tessera_desktop::app::Entry::default()
        });
        picker.update_app_catalog(&catalog);
        picker
    }

    fn params(choices: &[&str], last_choice: Option<&str>) -> AppPickParams {
        AppPickParams {
            choices: choices.iter().map(|c| c.to_string()).collect(),
            subject: None,
            last_choice: last_choice.map(|c| c.to_string()),
        }
    }

    #[test]
    fn choices_resolve_names_from_the_catalog() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&["firefox.desktop", "unknown.app.desktop"], None));
        assert!(picker.is_active());
        assert_eq!(picker.rows[0].name, "Firefox");
        assert_eq!(picker.rows[1].name, "unknown.app");
    }

    #[test]
    fn startup_wm_class_resolves_to_the_catalog_entry() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&["example-editor"], None));
        assert_eq!(picker.rows[0].name, "Example Editor");
    }

    #[test]
    fn last_choice_is_preselected_when_present() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(
            &["firefox.desktop", "org.example.Editor.desktop"],
            Some("org.example.Editor.desktop"),
        ));
        assert_eq!(picker.selected, 1);
    }

    #[test]
    fn enter_confirms_the_highlighted_candidate() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&["firefox.desktop"], None));
        let mut out = ChromeEvents::default();
        picker.key_char(
            &KeyChar {
                keysym: tessera_primitives::input::XKB_KEY_Return,
                ch: None,
                mods: tessera_primitives::input::Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(picker.take_confirmed().as_deref(), Some("firefox.desktop"));
        assert!(!picker.is_active());
    }

    #[test]
    fn escape_cancels() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&["firefox.desktop"], None));
        let mut out = ChromeEvents::default();
        picker.key_char(
            &KeyChar {
                keysym: tessera_primitives::input::XKB_KEY_Escape,
                ch: None,
                mods: tessera_primitives::input::Mods::NONE,
            },
            &mut out,
        );
        assert!(picker.take_cancelled());
        assert!(!picker.is_active());
    }

    #[test]
    fn a_cancelled_picker_owns_its_vacated_output_across_the_ring() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&["firefox.desktop"], None));
        let mut out = ChromeEvents::default();
        picker.cancel(&mut out);
        assert!(picker.take_cancelled());
        assert!(!picker.is_active());
        assert!(
            picker.damage_pending(),
            "the close must keep frames arriving for the retirement window"
        );
        let regions = picker
            .damage_regions(&[], (1280.0, 800.0))
            .expect("the retired veil names a real footprint");
        assert_eq!(
            regions,
            vec![Rect {
                x: 0.0,
                y: 0.0,
                w: 1280.0,
                h: 800.0,
            }],
            "the veil covered the whole output, so its clear does too"
        );
    }

    #[test]
    fn the_panic_chord_command_cancels() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&["firefox.desktop"], None));
        let mut out = ChromeEvents::default();
        picker.command(ChromeCommand::DismissModal, &mut out);
        assert!(picker.take_cancelled());
        assert!(!picker.is_active());
    }

    #[test]
    fn empty_choices_stay_closed() {
        let mut picker = picker_with_catalog();
        picker.start_app_pick(params(&[], None));
        assert!(!picker.is_active());
    }

    #[test]
    fn the_active_picker_paints_its_own_veil_and_panel() {
        let mut picker = picker_with_catalog();
        let display = (1280.0, 800.0);
        assert!(!picker.exclusive_presentation_active());

        picker.start_app_pick(params(&["firefox.desktop"], None));
        assert!(
            picker.exclusive_presentation_active(),
            "a consent picker owns the chrome band while it is open"
        );
        // The panel body is painted by the picker itself at the shared
        // prominent-panel radius; there is no compositor material beneath it.
        let layout = PickerLayout::for_display(display, Reserved::default(), false);
        let design = Design::dark();
        let body = design
            .surfaces
            .for_role(tessera_design::SurfaceRole::ProminentPanel);
        assert_eq!(
            body.body.components().3,
            255,
            "the panel body is opaque in the default material"
        );
        assert!(layout.panel.w > 0.0 && layout.panel.h > 0.0);
        // The veil dims the whole output so the panel is the only live surface.
        let veil = materials::modal_scrim(&design, 1.0);
        assert_eq!(veil.corner_radii.tl, 0.0);
        assert!(veil.bg.components().3 > 0);
    }
}
