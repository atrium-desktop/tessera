//! Modern macOS-style Dock application context menu with G2 curvature-continuous
//! callout geometry, aligned checkmark + window-icon rows, vibrant accent hover
//! pill, `Options ▸` flyout submenu, and full keyboard navigation.

use optics_ui::{Align, Color, CornerRadii, Frame, Icon, Input, Insets, LayoutOpts, Rect};
use tessera_design::icons::Glyph;
use tessera_design::{Design, SurfaceRole, materials, themes};
use tessera_desktop::app::Entry;
use tessera_desktop::window::{Window, WindowId};
use tessera_primitives::input::{KeyAction, KeyChar, key_action};

use tessera_shell::callout::{
    CalloutLayout, G2_CURVATURE, callout_damage_bounds, layout_callout, place_callout,
};
use tessera_shell::component::{
    ChromeEvents, ChromeUpdate, Localizer, Message, POPUP_MARGIN, PinAction, PopupSide,
    WindowAction, ellipsize, place_popup_side_with_gap,
};
use tessera_shell::widgets::geom::contains;
use tessera_shell::widgets::menu::{
    DEFAULT_MENU_BEAK_GAP, DEFAULT_MENU_BEAK_HEIGHT, DEFAULT_MENU_BEAK_WIDTH,
    DEFAULT_MENU_CORNER_RADIUS, DEFAULT_MENU_PAD, DEFAULT_MENU_ROW_HEIGHT, DEFAULT_MENU_ROW_RADIUS,
    DEFAULT_MENU_SECTION_HEIGHT, DEFAULT_MENU_WIDTH, DEFAULT_SUBMENU_CORNER_RADIUS,
    DEFAULT_SUBMENU_WIDTH,
};

const MENU_WIDTH: f32 = DEFAULT_MENU_WIDTH;
const SUBMENU_WIDTH: f32 = DEFAULT_SUBMENU_WIDTH;
const MENU_PAD: f32 = DEFAULT_MENU_PAD;
const ROW_HEIGHT: f32 = DEFAULT_MENU_ROW_HEIGHT;
const SECTION_HEIGHT: f32 = DEFAULT_MENU_SECTION_HEIGHT;
const MENU_RADIUS: f32 = DEFAULT_MENU_CORNER_RADIUS;
const SUBMENU_RADIUS: f32 = DEFAULT_SUBMENU_CORNER_RADIUS;
const ROW_RADIUS: f32 = DEFAULT_MENU_ROW_RADIUS;
const BEAK_WIDTH: f32 = DEFAULT_MENU_BEAK_WIDTH;
const BEAK_HEIGHT: f32 = DEFAULT_MENU_BEAK_HEIGHT;
const BEAK_GAP: f32 = DEFAULT_MENU_BEAK_GAP;
const SUBMENU_GAP: f32 = 2.0;
const SUBMENU_BRIDGE_PAD: f32 = 6.0;
const SEPARATOR_INSET: f32 = 10.0;
const GUTTER_WIDTH: f32 = 16.0;
const WINDOW_ICON_WIDTH: f32 = 15.0;
const ICON_TEXT_GAP: f32 = 6.0;
const MAX_WINDOW_ROWS: usize = 8;

#[derive(Clone)]
struct Target {
    _label: String,
    entry: Option<Entry>,
    windows: Vec<WindowId>,
    pin_action: Option<PinAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmenuId {
    Window(WindowId),
    Options,
}

#[derive(Clone, Debug, PartialEq)]
enum MenuAction {
    None,
    OpenSubmenu(SubmenuId),
    Spawn(Box<Entry>),
    Focus(WindowId),
    ShowAllWindows,
    Minimize(Vec<WindowId>),
    Restore(Vec<WindowId>),
    SetMaximized(WindowId, bool),
    SetAlwaysOnTop(WindowId, bool),
    Close(Vec<WindowId>),
    Page(usize),
    Pin(String),
    Unpin(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeadingMark {
    None,
    Check,
    Minimized,
}

#[derive(Clone)]
struct MenuRow {
    label: String,
    mark: LeadingMark,
    window_icon: bool,
    always_on_top_badge: bool,
    submenu: Option<SubmenuId>,
    disabled: bool,
    action: MenuAction,
}

impl MenuRow {
    fn plain(label: impl Into<String>, action: MenuAction) -> Self {
        Self {
            label: label.into(),
            mark: LeadingMark::None,
            window_icon: false,
            always_on_top_badge: false,
            submenu: None,
            disabled: matches!(action, MenuAction::None),
            action,
        }
    }
}

/// App-anchored macOS-style callout context menu.
///
/// The target stores durable window ids rather than borrowed frame data; every
/// render resolves them against the current snapshot so a window disappearing
/// while the menu is open is harmless.
pub struct AppMenu {
    layer_id: &'static str,
    target: Option<Target>,
    owner: Rect,
    just_opened: bool,
    window_offset: usize,
    maximize_controls: bool,
    /// The side of the owning tile the popup opens toward.
    side: PopupSide,
    /// Design snapshot relayed via [`ChromeUpdate::Appearance`].
    design: Design,
    /// Which flyout submenu (a window's action menu or `Options ▸`) is open.
    open_submenu: Option<SubmenuId>,
    /// Cached main-menu layout from the latest render (for accurate submenu
    /// anchoring, hit-testing, and damage envelopes).
    last_main_layout: Option<CalloutLayout>,
    /// Cached trigger row rects in screen coordinates from the latest render,
    /// keyed by [`SubmenuId`].
    last_submenu_triggers: Vec<(SubmenuId, Rect)>,
    /// Cached open flyout submenu rect from the latest render.
    last_submenu_rect: Option<Rect>,
    /// Highlighted row index in the main menu (keyboard or pointer).
    active_main_row: Option<usize>,
    /// Highlighted row index in the open flyout submenu (keyboard or pointer).
    active_sub_row: Option<usize>,
    /// Last pointer coordinate seen by `render`, to detect pointer movement vs
    /// keyboard navigation.
    last_pointer: Option<(f32, f32)>,
    /// Queued keyboard action from [`Self::key_char`] to be resolved against
    /// the live row model on the next render pass.
    pending_key: Option<KeyAction>,
    pending_pin_actions: Vec<PinAction>,
    pending_toggle_vista: bool,
}

impl AppMenu {
    pub fn new(layer_id: &'static str, maximize_controls: bool) -> Self {
        AppMenu {
            layer_id,
            target: None,
            owner: Rect::ZERO,
            just_opened: false,
            window_offset: 0,
            maximize_controls,
            side: PopupSide::default(),
            design: Design::dark(),
            open_submenu: None,
            last_main_layout: None,
            last_submenu_triggers: Vec::new(),
            last_submenu_rect: None,
            active_main_row: None,
            active_sub_row: None,
            last_pointer: None,
            pending_key: None,
            pending_pin_actions: Vec::new(),
            pending_toggle_vista: false,
        }
    }

    pub fn take_pin_actions(&mut self) -> Vec<PinAction> {
        std::mem::take(&mut self.pending_pin_actions)
    }

    pub fn take_toggle_vista(&mut self) -> bool {
        std::mem::take(&mut self.pending_toggle_vista)
    }

    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    pub fn open(
        &mut self,
        label: impl Into<String>,
        entry: Option<Entry>,
        windows: impl IntoIterator<Item = WindowId>,
        owner: Rect,
        pin_action: Option<PinAction>,
    ) {
        let mut ids = Vec::new();
        for id in windows {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        self.target = Some(Target {
            _label: label.into(),
            entry,
            windows: ids,
            pin_action,
        });
        self.owner = owner;
        self.just_opened = true;
        self.window_offset = 0;
        self.open_submenu = None;
        self.last_main_layout = None;
        self.last_submenu_triggers.clear();
        self.last_submenu_rect = None;
        self.active_main_row = None;
        self.active_sub_row = None;
        self.last_pointer = None;
        self.pending_key = None;
    }

    /// Keep the popup attached to an animated dock tile while it is open.
    pub fn set_owner(&mut self, owner: Rect) {
        self.owner = owner;
    }

    /// Open the popup toward `side` of the owner from now on.
    pub fn set_side(&mut self, side: PopupSide) {
        self.side = side;
    }

    /// Explicitly synchronize the active design snapshot.
    pub fn set_design(&mut self, design: Design) {
        self.design = design;
    }

    pub fn dismiss(&mut self) {
        self.target = None;
        self.just_opened = false;
        self.window_offset = 0;
        self.open_submenu = None;
        self.last_main_layout = None;
        self.last_submenu_triggers.clear();
        self.last_submenu_rect = None;
        self.active_main_row = None;
        self.active_sub_row = None;
        self.last_pointer = None;
        self.pending_key = None;
    }

    /// Queue keyboard navigation / activation while the menu captures keyboard
    /// focus. Returns `true` when the key was handled (so the host repaints).
    pub fn key_char(&mut self, key: &KeyChar) -> bool {
        if !self.is_open() {
            return false;
        }
        let action = key_action(key.keysym, key.ch);
        match action {
            KeyAction::Escape => {
                if self.open_submenu.is_some() {
                    self.open_submenu = None;
                    self.active_sub_row = None;
                } else {
                    self.dismiss();
                }
                true
            }
            KeyAction::Up
            | KeyAction::Down
            | KeyAction::Left
            | KeyAction::Right
            | KeyAction::Enter => {
                self.pending_key = Some(action);
                true
            }
            _ => false,
        }
    }

    /// Conservative bounding box covering the main callout (including beak) and
    /// any open flyout submenu. Used for damage retirement and hit tests.
    pub fn bounds(&self, display: (f32, f32)) -> Option<Rect> {
        let main = self.main_callout_layout(display)?;
        let mut rect = main.outer;
        if self.open_submenu.is_some()
            && let Some(sub) = self.last_submenu_rect
        {
            rect = union_rect(rect, sub);
        }
        Some(rect)
    }

    /// Exact damage envelope covering the main callout's beak + shadow halo and
    /// the open submenu's shadow halo.
    pub fn damage_bounds(&self, display: (f32, f32)) -> Option<Rect> {
        let main = self.main_callout_layout(display)?;
        let mut rect = callout_damage_bounds(&self.design, SurfaceRole::Menu, main, 1.0);
        if self.open_submenu.is_some()
            && let Some(sub) = self.last_submenu_rect
        {
            let sub_env = materials::elevation_bounds(&self.design, SurfaceRole::Menu, sub, 1.0);
            rect = union_rect(rect, sub_env);
        }
        Some(rect)
    }

    /// Disjoint input rectangles covering the main callout and (when open) the
    /// active flyout submenu + narrow bridge between them.
    pub fn input_rects(&self, display: (f32, f32)) -> Vec<Rect> {
        let Some(main) = self.main_callout_layout(display) else {
            return Vec::new();
        };
        let mut rects = vec![main.outer];
        if self.open_submenu.is_some()
            && let Some(sub) = self.last_submenu_rect
        {
            rects.push(sub);
            if let Some(bridge) = submenu_bridge(main.body, sub) {
                rects.push(bridge);
            }
        }
        rects
    }

    pub fn contains(&self, x: f32, y: f32, display: (f32, f32)) -> bool {
        let Some(main) = self.main_callout_layout(display) else {
            return false;
        };
        if contains(main.outer, x, y) {
            return true;
        }
        if self.open_submenu.is_some()
            && let Some(sub) = self.last_submenu_rect
        {
            if contains(sub, x, y) {
                return true;
            }
            if submenu_bridge(main.body, sub).is_some_and(|bridge| contains(bridge, x, y)) {
                return true;
            }
        }
        false
    }

    /// Receive a host-owned appearance update relayed by the owning component.
    pub fn update(&mut self, update: ChromeUpdate<'_>) {
        if let ChromeUpdate::Appearance(design) = update {
            self.design = *design;
        }
    }

    /// Conservative main callout layout (reusing the exact rendered layout once
    /// available, or deriving a conservative height before the first render).
    fn main_callout_layout(&self, display: (f32, f32)) -> Option<CalloutLayout> {
        let target = self.target.as_ref()?;
        if let Some(layout) = self.last_main_layout {
            // Re-anchor in case the owner tile moved on a spring frame.
            let body = place_popup_side_with_gap(
                self.owner,
                (layout.body.w, layout.body.h),
                display,
                self.side,
                BEAK_GAP + BEAK_HEIGHT,
            );
            let resolved_side = resolved_popup_side(self.owner, body, self.side);
            return Some(layout_callout(
                body,
                self.owner,
                resolved_side,
                MENU_RADIUS,
                BEAK_WIDTH,
                BEAK_HEIGHT,
            ));
        }
        let window_rows = target.windows.len().min(MAX_WINDOW_ROWS);
        let paging = if target.windows.len() > MAX_WINDOW_ROWS {
            2
        } else {
            0
        };
        let app_row = usize::from(target.entry.is_some());
        let options_row = usize::from(target.pin_action.is_some());
        let lifecycle_rows = if target.windows.is_empty() { 0 } else { 3 };
        let rows = window_rows + paging + app_row + options_row + lifecycle_rows;
        let groups = usize::from(!target.windows.is_empty())
            + app_row
            + options_row
            + usize::from(!target.windows.is_empty());
        let height = menu_height(rows.max(1), groups.saturating_sub(1));
        let body = place_popup_side_with_gap(
            self.owner,
            (MENU_WIDTH, height),
            display,
            self.side,
            BEAK_GAP + BEAK_HEIGHT,
        );
        let resolved_side = resolved_popup_side(self.owner, body, self.side);
        Some(layout_callout(
            body,
            self.owner,
            resolved_side,
            MENU_RADIUS,
            BEAK_WIDTH,
            BEAK_HEIGHT,
        ))
    }

    pub fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        windows: &[Window],
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let display = input.display_size();
        let pointer = input.cursor();

        let left_pressed = input.mouse_pressed(optics_ui::MouseButton::Left);
        let any_pressed = left_pressed
            || input.mouse_pressed(optics_ui::MouseButton::Right)
            || input.mouse_pressed(optics_ui::MouseButton::Middle);
        if !self.just_opened && any_pressed && !self.contains(pointer.0, pointer.1, display) {
            self.dismiss();
            return;
        }
        let allow_click = !self.just_opened && left_pressed;
        self.just_opened = false;

        let live: Vec<&Window> = target
            .windows
            .iter()
            .filter_map(|id| windows.iter().find(|window| window.id == *id))
            .collect();
        if live.is_empty() && target.entry.is_none() && target.pin_action.is_none() {
            self.dismiss();
            return;
        }

        let last_page = live.len().saturating_sub(1) / MAX_WINDOW_ROWS * MAX_WINDOW_ROWS;
        self.window_offset = self.window_offset.min(last_page);

        let (main_groups, submenus) = build_menu_groups(
            &target,
            &live,
            self.window_offset,
            self.maximize_controls,
            i18n,
        );
        if main_groups.is_empty() {
            self.dismiss();
            return;
        }

        if let Some(open_id) = self.open_submenu
            && !submenus.iter().any(|(id, _)| *id == open_id)
        {
            self.open_submenu = None;
            self.active_sub_row = None;
            self.last_submenu_rect = None;
        }

        let has_window_gutter = !live.is_empty();
        let main_row_count: usize = main_groups.iter().map(Vec::len).sum();
        let main_height = menu_height(main_row_count, main_groups.len().saturating_sub(1));
        let main_body = place_popup_side_with_gap(
            self.owner,
            (MENU_WIDTH, main_height),
            display,
            self.side,
            BEAK_GAP + BEAK_HEIGHT,
        );
        let resolved_side = resolved_popup_side(self.owner, main_body, self.side);
        let main_layout = layout_callout(
            main_body,
            self.owner,
            resolved_side,
            MENU_RADIUS,
            BEAK_WIDTH,
            BEAK_HEIGHT,
        );
        self.last_main_layout = Some(main_layout);

        // Compute exact row rectangles for the main menu and cache every
        // submenu trigger rect.
        let main_rows_flat = flatten_group_rects(&main_groups, main_body);
        self.last_submenu_triggers.clear();
        for (row, rect) in &main_rows_flat {
            if let Some(sub_id) = row.submenu {
                self.last_submenu_triggers.push((sub_id, *rect));
            }
        }

        // Pointer movement updates hover state; keyboard navigation overrides
        // until the pointer moves again.
        let prev_pointer = self.last_pointer;
        let pointer_moved = prev_pointer.is_none_or(|prev| {
            (prev.0 - pointer.0).abs() > 0.5 || (prev.1 - pointer.1).abs() > 0.5
        });
        self.last_pointer = Some(pointer);

        let hovered_main = main_rows_flat
            .iter()
            .enumerate()
            .find(|(_, (_, rect))| contains(*rect, pointer.0, pointer.1))
            .map(|(i, _)| i);

        // Compute the currently open submenu's geometry before hover resolution
        // so moving across the bridge (or diagonally toward it) keeps it open.
        let active_sub_groups_before = self.open_submenu.and_then(|open_id| {
            submenus
                .iter()
                .find(|(id, _)| *id == open_id)
                .map(|(_, groups)| groups)
        });
        let parent_row_before = self.open_submenu.and_then(|open_id| {
            main_rows_flat
                .iter()
                .position(|(row, _)| row.submenu == Some(open_id))
        });
        let submenu_rect_before =
            self.open_submenu
                .zip(active_sub_groups_before)
                .and_then(|(open_id, groups)| {
                    let trigger = self
                        .last_submenu_triggers
                        .iter()
                        .find(|(id, _)| *id == open_id)
                        .map(|(_, rect)| *rect)?;
                    let count: usize = groups.iter().map(Vec::len).sum();
                    let height = menu_height(count, groups.len().saturating_sub(1));
                    Some(place_submenu(
                        main_body,
                        trigger,
                        (SUBMENU_WIDTH, height),
                        display,
                    ))
                });
        let sub_rows_before = submenu_rect_before
            .zip(active_sub_groups_before)
            .map(|(rect, groups)| flatten_group_rects(groups, rect))
            .unwrap_or_default();

        let hovered_sub_before = sub_rows_before
            .iter()
            .enumerate()
            .find(|(_, (_, rect))| contains(*rect, pointer.0, pointer.1))
            .map(|(i, _)| i);

        let in_submenu_or_bridge = submenu_rect_before.is_some_and(|sub| {
            contains(sub, pointer.0, pointer.1)
                || submenu_bridge(main_body, sub)
                    .is_some_and(|bridge| contains(bridge, pointer.0, pointer.1))
        });

        let aiming_at_open_submenu = prev_pointer
            .zip(submenu_rect_before)
            .is_some_and(|(prev, sub)| aiming_at_submenu(prev, pointer, main_body, sub));

        let prev_open_submenu = self.open_submenu;
        if pointer_moved {
            if let Some(sub_i) = hovered_sub_before {
                self.active_sub_row = Some(sub_i);
                self.active_main_row = parent_row_before;
            } else if in_submenu_or_bridge {
                self.active_sub_row = None;
                self.active_main_row = parent_row_before;
            } else if let Some(main_i) = hovered_main {
                if aiming_at_open_submenu && Some(main_i) != parent_row_before {
                    // Preserve the open submenu while the pointer travels
                    // diagonally across a sibling row toward the flyout.
                    self.active_main_row = parent_row_before;
                    self.active_sub_row = None;
                } else {
                    self.active_main_row = Some(main_i);
                    self.active_sub_row = None;
                    let row_sub = main_rows_flat[main_i].0.submenu;
                    self.open_submenu =
                        row_sub.filter(|id| submenus.iter().any(|(sub_id, _)| sub_id == id));
                }
            } else if !contains(main_body, pointer.0, pointer.1) {
                self.active_main_row = None;
                self.active_sub_row = None;
            }
        }

        // Resolve any queued keyboard action.
        // Keyboard navigation stays on the main menu until the user explicitly
        // enters a submenu (via Right or by moving the pointer into it).
        let mut selected: Option<MenuAction> = None;
        if let Some(key) = self.pending_key.take() {
            out.scene_changed = true;
            let in_submenu_focus = self.open_submenu.is_some() && self.active_sub_row.is_some();
            match key {
                KeyAction::Up => {
                    if in_submenu_focus {
                        self.active_sub_row =
                            step_enabled(&sub_rows_before, self.active_sub_row, -1);
                    } else {
                        self.open_submenu = None;
                        self.active_sub_row = None;
                        self.active_main_row =
                            step_enabled(&main_rows_flat, self.active_main_row, -1);
                    }
                }
                KeyAction::Down => {
                    if in_submenu_focus {
                        self.active_sub_row =
                            step_enabled(&sub_rows_before, self.active_sub_row, 1);
                    } else {
                        self.open_submenu = None;
                        self.active_sub_row = None;
                        self.active_main_row =
                            step_enabled(&main_rows_flat, self.active_main_row, 1);
                    }
                }
                KeyAction::Right => {
                    if !in_submenu_focus
                        && let Some(idx) = self.active_main_row
                        && let Some((row, _)) = main_rows_flat.get(idx)
                        && let Some(sub_id) = row.submenu
                        && let Some((_, groups)) = submenus.iter().find(|(id, _)| *id == sub_id)
                    {
                        self.open_submenu = Some(sub_id);
                        let temp = flatten_group_rects(groups, Rect::ZERO);
                        self.active_sub_row = first_enabled(&temp);
                    }
                }
                KeyAction::Left => {
                    if self.open_submenu.is_some() {
                        self.open_submenu = None;
                        self.active_sub_row = None;
                    }
                }
                KeyAction::Enter => {
                    if let Some(idx) = self.active_sub_row
                        && self.open_submenu.is_some()
                    {
                        if let Some((row, _)) = sub_rows_before.get(idx)
                            && !row.disabled
                        {
                            selected = Some(row.action.clone());
                        }
                    } else if let Some(idx) = self.active_main_row
                        && let Some((row, _)) = main_rows_flat.get(idx)
                        && !row.disabled
                    {
                        if let MenuAction::OpenSubmenu(sub_id) = row.action {
                            if let Some((_, groups)) = submenus.iter().find(|(id, _)| *id == sub_id)
                            {
                                self.open_submenu = Some(sub_id);
                                let temp = flatten_group_rects(groups, Rect::ZERO);
                                self.active_sub_row = first_enabled(&temp);
                            }
                        } else {
                            selected = Some(row.action.clone());
                        }
                    }
                }
                _ => {}
            }
        }

        // Recompute the active submenu geometry after pointer/keyboard updates.
        let active_sub_groups = self.open_submenu.and_then(|open_id| {
            submenus
                .iter()
                .find(|(id, _)| *id == open_id)
                .map(|(_, groups)| groups)
        });
        let submenu_rect =
            self.open_submenu
                .zip(active_sub_groups)
                .and_then(|(open_id, groups)| {
                    let trigger = self
                        .last_submenu_triggers
                        .iter()
                        .find(|(id, _)| *id == open_id)
                        .map(|(_, rect)| *rect)?;
                    let count: usize = groups.iter().map(Vec::len).sum();
                    let height = menu_height(count, groups.len().saturating_sub(1));
                    Some(place_submenu(
                        main_body,
                        trigger,
                        (SUBMENU_WIDTH, height),
                        display,
                    ))
                });
        let sub_rows_flat = submenu_rect
            .zip(active_sub_groups)
            .map(|(rect, groups)| flatten_group_rects(groups, rect))
            .unwrap_or_default();
        let hovered_sub = sub_rows_flat
            .iter()
            .enumerate()
            .find(|(_, (_, rect))| contains(*rect, pointer.0, pointer.1))
            .map(|(i, _)| i);

        if self.open_submenu != prev_open_submenu {
            out.scene_changed = true;
        }

        // Pointer click activation.
        if selected.is_none() && allow_click {
            if let Some(sub_i) = hovered_sub
                && let Some((row, _)) = sub_rows_flat.get(sub_i)
                && !row.disabled
            {
                selected = Some(row.action.clone());
            } else if let Some(main_i) = hovered_main
                && let Some((row, _)) = main_rows_flat.get(main_i)
                && !row.disabled
            {
                if let MenuAction::OpenSubmenu(sub_id) = row.action {
                    self.open_submenu = Some(sub_id);
                    out.scene_changed = true;
                } else {
                    selected = Some(row.action.clone());
                }
            }
        }

        self.last_submenu_rect = submenu_rect;

        // ---- Paint main G2 callout menu -----------------------------------
        let design = self.design;
        let original_theme = frame.theme();
        let menu_theme = themes::menu(original_theme, &design);
        frame.set_theme(menu_theme);

        let active_main = self.active_main_row;
        let open_submenu = self.open_submenu;
        place_callout(
            frame,
            self.layer_id,
            SurfaceRole::Menu,
            &design,
            main_layout,
            MENU_RADIUS,
            |frame| {
                render_menu_contents(
                    frame,
                    &design,
                    menu_theme,
                    main_body.w,
                    main_body.h,
                    &main_groups,
                    has_window_gutter,
                    active_main,
                    open_submenu,
                    "main",
                );
            },
        );

        // ---- Paint active G2 flyout submenu -------------------------------
        if let (Some(sub_id_enum), Some(sub_rect), Some(sub_groups)) =
            (self.open_submenu, submenu_rect, active_sub_groups)
        {
            let sub_layout = CalloutLayout {
                body: sub_rect,
                outer: sub_rect,
                beak: None,
            };
            let active_sub = self.active_sub_row;
            let sub_layer_id = match sub_id_enum {
                SubmenuId::Options => format!("{}-options", self.layer_id),
                SubmenuId::Window(id) => format!("{}-window-{}", self.layer_id, id.0),
            };
            place_callout(
                frame,
                &sub_layer_id,
                SurfaceRole::Menu,
                &design,
                sub_layout,
                SUBMENU_RADIUS,
                |frame| {
                    render_menu_contents(
                        frame, &design, menu_theme, sub_rect.w, sub_rect.h, sub_groups, true,
                        active_sub, None, "sub",
                    );
                },
            );
        }

        frame.set_theme(original_theme);

        // ---- Dispatch chosen action ---------------------------------------
        if let Some(action) = selected {
            match action {
                MenuAction::None | MenuAction::OpenSubmenu(_) => return,
                MenuAction::Page(offset) => {
                    self.window_offset = offset;
                    self.active_main_row = None;
                    self.open_submenu = None;
                    out.scene_changed = true;
                    return;
                }
                MenuAction::Spawn(entry) => out.activate_entry(*entry),
                MenuAction::Focus(id) => out.window_actions.push(WindowAction::Focus(id)),
                MenuAction::ShowAllWindows => self.pending_toggle_vista = true,
                MenuAction::Minimize(ids) => out
                    .window_actions
                    .extend(ids.into_iter().map(WindowAction::Minimize)),
                MenuAction::Restore(ids) => out
                    .window_actions
                    .extend(ids.into_iter().map(WindowAction::Focus)),
                MenuAction::SetMaximized(id, maximized) => out
                    .window_actions
                    .push(WindowAction::SetMaximized(id, maximized)),
                MenuAction::SetAlwaysOnTop(id, on_top) => out
                    .window_actions
                    .push(WindowAction::SetAlwaysOnTop(id, on_top)),
                MenuAction::Close(ids) => out
                    .window_actions
                    .extend(ids.into_iter().map(WindowAction::Close)),
                MenuAction::Pin(id) => self.pending_pin_actions.push(PinAction::Pin(id)),
                MenuAction::Unpin(id) => self.pending_pin_actions.push(PinAction::Unpin(id)),
            }
            out.scene_changed = true;
            self.dismiss();
        }
    }
}

type MenuGroups = Vec<Vec<MenuRow>>;
type SubmenuEntry = (SubmenuId, MenuGroups);

/// Build the main-menu groups and all flyout submenus (one per controllable
/// window + app-level `Options ▸`).
fn build_menu_groups(
    target: &Target,
    live: &[&Window],
    window_offset: usize,
    maximize_controls: bool,
    i18n: &Localizer,
) -> (MenuGroups, Vec<SubmenuEntry>) {
    let mut submenus: Vec<SubmenuEntry> = Vec::new();

    // 1. Open windows: clicking a row focuses that window immediately;
    // hovering (or pressing Right) opens its per-window actions submenu.
    let mut window_rows = Vec::new();
    if window_offset > 0 {
        window_rows.push(MenuRow::plain(
            i18n.text(Message::PreviousWindows),
            MenuAction::Page(window_offset.saturating_sub(MAX_WINDOW_ROWS)),
        ));
    }
    for window in live.iter().skip(window_offset).take(MAX_WINDOW_ROWS) {
        let mark = if window.state.activated && !window.minimized {
            LeadingMark::Check
        } else if window.minimized {
            LeadingMark::Minimized
        } else {
            LeadingMark::None
        };
        let title = window
            .title
            .as_deref()
            .unwrap_or_else(|| i18n.text(Message::UntitledWindow));
        let label = if window.read_only {
            format!("{title} · {}", i18n.text(Message::ReadOnlyMirror))
        } else {
            title.to_string()
        };
        let submenu = if window.read_only {
            None
        } else {
            let sub_id = SubmenuId::Window(window.id);
            submenus.push((
                sub_id,
                build_window_submenu_groups(window, maximize_controls, i18n),
            ));
            Some(sub_id)
        };
        window_rows.push(MenuRow {
            label,
            mark,
            window_icon: true,
            always_on_top_badge: window.always_on_top
                && !window.read_only
                && !window.state.fullscreen,
            submenu,
            disabled: window.read_only,
            action: if window.read_only {
                MenuAction::None
            } else {
                MenuAction::Focus(window.id)
            },
        });
    }
    if window_offset + MAX_WINDOW_ROWS < live.len() {
        window_rows.push(MenuRow::plain(
            i18n.text(Message::MoreWindows),
            MenuAction::Page(window_offset + MAX_WINDOW_ROWS),
        ));
    }

    // 2. App creation / open.
    let mut launch_rows = Vec::new();
    if let Some(entry) = target.entry.clone() {
        launch_rows.push(MenuRow::plain(
            if live.is_empty() {
                i18n.text(Message::Open)
            } else {
                i18n.text(Message::NewWindow)
            },
            MenuAction::Spawn(Box::new(entry)),
        ));
    }

    // 3. App-level `Options ▸` submenu (Dock pin state).
    let mut options_trigger_rows = Vec::new();
    if let Some(pin_action) = &target.pin_action {
        let pin_row = match pin_action {
            PinAction::Pin(id) => MenuRow {
                label: i18n.text(Message::PinToDock).to_string(),
                mark: LeadingMark::None,
                window_icon: false,
                always_on_top_badge: false,
                submenu: None,
                disabled: false,
                action: MenuAction::Pin(id.clone()),
            },
            PinAction::Unpin(id) => MenuRow {
                label: i18n.text(Message::PinToDock).to_string(),
                mark: LeadingMark::Check,
                window_icon: false,
                always_on_top_badge: false,
                submenu: None,
                disabled: false,
                action: MenuAction::Unpin(id.clone()),
            },
        };
        submenus.push((SubmenuId::Options, vec![vec![pin_row]]));
        options_trigger_rows.push(MenuRow {
            label: i18n.text(Message::Options).to_string(),
            mark: LeadingMark::None,
            window_icon: false,
            always_on_top_badge: false,
            submenu: Some(SubmenuId::Options),
            disabled: false,
            action: MenuAction::OpenSubmenu(SubmenuId::Options),
        });
    }

    // 4. Bottom app-level lifecycle group with unified Minimize / Restore / Close semantics.
    let mut lifecycle_rows = Vec::new();
    let controllable: Vec<&Window> = live.iter().copied().filter(|w| !w.read_only).collect();
    if !controllable.is_empty() {
        let multi = controllable.len() > 1;
        lifecycle_rows.push(MenuRow::plain(
            i18n.text(Message::ShowAllWindows),
            MenuAction::ShowAllWindows,
        ));
        let visible: Vec<WindowId> = controllable
            .iter()
            .filter(|w| !w.minimized)
            .map(|w| w.id)
            .collect();
        if !visible.is_empty() {
            let label = if multi {
                i18n.text(Message::MinimizeAllWindows)
            } else {
                i18n.text(Message::MinimizeWindow)
            };
            lifecycle_rows.push(MenuRow::plain(label, MenuAction::Minimize(visible)));
        } else {
            let hidden: Vec<WindowId> = controllable.iter().map(|w| w.id).collect();
            let label = if multi {
                i18n.text(Message::RestoreAllWindows)
            } else {
                i18n.text(Message::RestoreWindow)
            };
            lifecycle_rows.push(MenuRow::plain(label, MenuAction::Restore(hidden)));
        }
        let all_ids: Vec<WindowId> = controllable.iter().map(|w| w.id).collect();
        let close_label = if multi {
            i18n.text(Message::CloseAllWindows)
        } else {
            i18n.text(Message::CloseWindow)
        };
        lifecycle_rows.push(MenuRow::plain(close_label, MenuAction::Close(all_ids)));
    }

    let main_groups = [
        window_rows,
        launch_rows,
        options_trigger_rows,
        lifecycle_rows,
    ]
    .into_iter()
    .filter(|group| !group.is_empty())
    .collect();
    (main_groups, submenus)
}

/// Build the per-window action submenu groups for a single controllable window.
fn build_window_submenu_groups(
    window: &Window,
    maximize_controls: bool,
    i18n: &Localizer,
) -> Vec<Vec<MenuRow>> {
    let mut state_rows = Vec::new();
    if window.minimized {
        state_rows.push(MenuRow::plain(
            i18n.text(Message::RestoreWindow),
            MenuAction::Focus(window.id),
        ));
        if maximize_controls && !window.state.fullscreen {
            state_rows.push(always_on_top_row(window, i18n));
        }
    } else {
        state_rows.push(MenuRow::plain(
            i18n.text(Message::MinimizeWindow),
            MenuAction::Minimize(vec![window.id]),
        ));
        if maximize_controls && !window.state.fullscreen {
            state_rows.push(MenuRow::plain(
                if window.state.maximized {
                    i18n.text(Message::RestoreWindow)
                } else {
                    i18n.text(Message::MaximizeWindow)
                },
                MenuAction::SetMaximized(window.id, !window.state.maximized),
            ));
            state_rows.push(always_on_top_row(window, i18n));
        }
    }

    let close_rows = vec![MenuRow::plain(
        i18n.text(Message::CloseWindow),
        MenuAction::Close(vec![window.id]),
    )];

    vec![state_rows, close_rows]
}

fn render_menu_contents(
    frame: &mut Frame,
    design: &Design,
    menu_theme: optics_ui::Theme,
    width: f32,
    height: f32,
    groups: &[Vec<MenuRow>],
    leading_gutter: bool,
    active_row: Option<usize>,
    open_submenu: Option<SubmenuId>,
    id_prefix: &str,
) {
    let inner_w = (width - MENU_PAD * 2.0).max(1.0);
    let accent = design.colors.application_accent;
    let separator_color = design.colors.menu_border;
    let font_size = design.typography.body;

    frame
        .column()
        .with_opts(&LayoutOpts {
            width,
            height,
            gap: 0.0,
            padding: Insets::all(MENU_PAD),
            ..Default::default()
        })
        .show(|frame| {
            let mut row_index = 0usize;
            for (group_index, group) in groups.iter().enumerate() {
                if group_index > 0 {
                    // Inset horizontal hairline separator matching macOS menus.
                    frame
                        .row()
                        .with_opts(&LayoutOpts {
                            width: inner_w,
                            height: SECTION_HEIGHT,
                            padding: Insets {
                                top: 0.0,
                                right: SEPARATOR_INSET,
                                bottom: 0.0,
                                left: SEPARATOR_INSET,
                            },
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|frame| {
                            frame
                                .column()
                                .with_opts(&LayoutOpts {
                                    width: (inner_w - SEPARATOR_INSET * 2.0).max(1.0),
                                    height: 1.0,
                                    bg: separator_color,
                                    ..Default::default()
                                })
                                .show(|_| {});
                        });
                }

                let group_start = row_index;
                row_index += group.len();
                frame.for_each(
                    group.iter().enumerate(),
                    |(offset, _)| (id_prefix, group_start + *offset),
                    |frame, (offset, row)| {
                        let current_row = group_start + offset;
                        let is_active = !row.disabled && active_row == Some(current_row);
                        let has_submenu = row.submenu.is_some();
                        let is_submenu_parent =
                            open_submenu.is_some() && row.submenu == open_submenu && !is_active;
                        let row_bg = if is_active {
                            accent
                        } else if is_submenu_parent {
                            design.colors.menu_surface_hover
                        } else {
                            Color::TRANSPARENT
                        };
                        let fg = if row.disabled {
                            design.colors.menu_text_disabled
                        } else if is_active {
                            design.colors.on_accent
                        } else {
                            design.colors.menu_text
                        };
                        frame.set_theme(menu_theme.with_fg(fg));

                        let pad_left = 6.0;
                        let pad_right = 8.0;
                        let chevron_space = if has_submenu { 16.0 } else { 0.0 };
                        let badge_space = if row.always_on_top_badge { 12.0 } else { 0.0 };
                        let gutter_space = if leading_gutter { GUTTER_WIDTH } else { 4.0 };
                        let icon_space = if row.window_icon {
                            WINDOW_ICON_WIDTH + ICON_TEXT_GAP
                        } else {
                            0.0
                        };
                        let text_max = (inner_w
                            - pad_left
                            - pad_right
                            - gutter_space
                            - icon_space
                            - badge_space
                            - chevron_space)
                            .max(12.0);
                        let label = ellipsize(frame, &row.label, font_size, text_max);

                        frame
                            .row()
                            .with_opts(&LayoutOpts {
                                width: inner_w,
                                height: ROW_HEIGHT,
                                bg: row_bg,
                                corner_radii: CornerRadii::uniform(ROW_RADIUS),
                                corner_curvature: G2_CURVATURE,
                                padding: Insets {
                                    top: 0.0,
                                    right: pad_right,
                                    bottom: 0.0,
                                    left: pad_left,
                                },
                                gap: 0.0,
                                cross: Align::Center,
                                ..Default::default()
                            })
                            .show(|frame| {
                                // 1. Left state gutter (checkmark / minimized dash).
                                if leading_gutter {
                                    frame
                                        .row()
                                        .with_opts(&LayoutOpts {
                                            width: GUTTER_WIDTH,
                                            height: ROW_HEIGHT,
                                            align: Align::Center,
                                            cross: Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|frame| match row.mark {
                                            LeadingMark::Check => {
                                                frame.icon(optics_ui::Icon::Check, 11.0)
                                            }
                                            LeadingMark::Minimized => {
                                                frame.label_with(
                                                    "–",
                                                    &optics_ui::LabelOpts {
                                                        size: design.typography.label,
                                                        ..Default::default()
                                                    },
                                                );
                                            }
                                            LeadingMark::None => {}
                                        });
                                } else {
                                    frame
                                        .row()
                                        .with_opts(&LayoutOpts {
                                            width: 4.0,
                                            height: ROW_HEIGHT,
                                            ..Default::default()
                                        })
                                        .show(|_| {});
                                }

                                // 2. Optional crisp vector window glyph.
                                if row.window_icon {
                                    frame
                                        .row()
                                        .with_opts(&LayoutOpts {
                                            width: WINDOW_ICON_WIDTH + ICON_TEXT_GAP,
                                            height: ROW_HEIGHT,
                                            padding: Insets {
                                                top: 0.0,
                                                right: ICON_TEXT_GAP,
                                                bottom: 0.0,
                                                left: 0.0,
                                            },
                                            align: Align::Center,
                                            cross: Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|frame| {
                                            frame.icon(Glyph::AppWindow, 14.0);
                                        });
                                }

                                // 3. Label (stretches to push submenu chevron right).
                                frame
                                    .row()
                                    .with_opts(&LayoutOpts {
                                        width: text_max,
                                        height: ROW_HEIGHT,
                                        cross: Align::Center,
                                        ..Default::default()
                                    })
                                    .show(|frame| {
                                        frame.label_with(
                                            &label,
                                            &optics_ui::LabelOpts {
                                                size: font_size,
                                                ..Default::default()
                                            },
                                        );
                                    });

                                // 4. Optional Always-on-Top dot indicator.
                                if row.always_on_top_badge {
                                    let dot_color = if is_active {
                                        design.colors.on_accent
                                    } else {
                                        accent
                                    };
                                    frame
                                        .row()
                                        .with_opts(&LayoutOpts {
                                            width: badge_space,
                                            height: ROW_HEIGHT,
                                            align: Align::Center,
                                            cross: Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|frame| {
                                            frame
                                                .column()
                                                .with_opts(&LayoutOpts {
                                                    width: 6.0,
                                                    height: 6.0,
                                                    bg: dot_color,
                                                    corner_radii: CornerRadii::uniform(3.0),
                                                    ..Default::default()
                                                })
                                                .show(|_| {});
                                        });
                                }

                                // 5. Right-aligned submenu chevron (`▸`).
                                if has_submenu {
                                    frame
                                        .row()
                                        .with_opts(&LayoutOpts {
                                            width: chevron_space,
                                            height: ROW_HEIGHT,
                                            align: Align::End,
                                            cross: Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|frame| {
                                            frame.icon(Icon::ChevronRight, 11.0);
                                        });
                                }
                            });
                    },
                );
            }
        });
}

fn flatten_group_rects(groups: &[Vec<MenuRow>], body: Rect) -> Vec<(MenuRow, Rect)> {
    let mut out = Vec::new();
    let mut y = body.y + MENU_PAD;
    let x = body.x + MENU_PAD;
    let w = (body.w - MENU_PAD * 2.0).max(1.0);
    for (group_index, group) in groups.iter().enumerate() {
        if group_index > 0 {
            y += SECTION_HEIGHT;
        }
        for row in group {
            out.push((
                row.clone(),
                Rect {
                    x,
                    y,
                    w,
                    h: ROW_HEIGHT,
                },
            ));
            y += ROW_HEIGHT;
        }
    }
    out
}

fn place_submenu(
    parent_body: Rect,
    trigger_row: Rect,
    size: (f32, f32),
    display: (f32, f32),
) -> Rect {
    let w = size.0.min((display.0 - POPUP_MARGIN * 2.0).max(1.0));
    let h = size.1.min((display.1 - POPUP_MARGIN * 2.0).max(1.0));
    let right_x = parent_body.x + parent_body.w + SUBMENU_GAP;
    let left_x = parent_body.x - SUBMENU_GAP - w;
    let x = if right_x + w <= display.0 - POPUP_MARGIN {
        right_x
    } else if left_x >= POPUP_MARGIN {
        left_x
    } else {
        right_x.clamp(
            POPUP_MARGIN,
            (display.0 - w - POPUP_MARGIN).max(POPUP_MARGIN),
        )
    };
    let y = (trigger_row.y - MENU_PAD).clamp(
        POPUP_MARGIN,
        (display.1 - h - POPUP_MARGIN).max(POPUP_MARGIN),
    );
    Rect { x, y, w, h }
}

fn submenu_bridge(parent: Rect, sub: Rect) -> Option<Rect> {
    let y0 = parent.y.min(sub.y) - SUBMENU_BRIDGE_PAD;
    let y1 = (parent.y + parent.h).max(sub.y + sub.h) + SUBMENU_BRIDGE_PAD;
    if sub.x >= parent.x + parent.w {
        Some(Rect {
            x: parent.x + parent.w - 1.0,
            y: y0,
            w: (sub.x - (parent.x + parent.w) + 2.0).max(2.0),
            h: y1 - y0,
        })
    } else if parent.x >= sub.x + sub.w {
        Some(Rect {
            x: sub.x + sub.w - 1.0,
            y: y0,
            w: (parent.x - (sub.x + sub.w) + 2.0).max(2.0),
            h: y1 - y0,
        })
    } else {
        None
    }
}

/// Safe aim-triangle check: returns `true` while the pointer moves horizontally
/// toward an open flyout submenu inside the triangle from `prev` to the
/// submenu's near vertical edge, preventing diagonal motion across sibling rows
/// from prematurely switching submenus.
fn aiming_at_submenu(prev: (f32, f32), curr: (f32, f32), parent: Rect, sub: Rect) -> bool {
    let dx = curr.0 - prev.0;
    let edge_x = if sub.x >= parent.x + parent.w {
        if dx <= 0.5 {
            return false;
        }
        sub.x
    } else if parent.x >= sub.x + sub.w {
        if dx >= -0.5 {
            return false;
        }
        sub.x + sub.w
    } else {
        return false;
    };
    let top = (edge_x, sub.y - SUBMENU_BRIDGE_PAD);
    let bottom = (edge_x, sub.y + sub.h + SUBMENU_BRIDGE_PAD);
    point_in_triangle(curr, prev, top, bottom)
}

fn point_in_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let cross = |u: (f32, f32), v: (f32, f32), w: (f32, f32)| {
        (u.0 - w.0) * (v.1 - w.1) - (v.0 - w.0) * (u.1 - w.1)
    };
    let d1 = cross(p, a, b);
    let d2 = cross(p, b, c);
    let d3 = cross(p, c, a);
    let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
    let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
    !(has_neg && has_pos)
}

fn first_enabled(rows: &[(MenuRow, Rect)]) -> Option<usize> {
    rows.iter().position(|(row, _)| !row.disabled)
}

fn step_enabled(rows: &[(MenuRow, Rect)], current: Option<usize>, delta: isize) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let n = rows.len() as isize;
    let start = match current {
        Some(i) => i as isize,
        None if delta > 0 => -1,
        None => n,
    };
    for step in 1..=n {
        let idx = (start + delta * step).rem_euclid(n) as usize;
        if !rows[idx].0.disabled {
            return Some(idx);
        }
    }
    None
}

fn resolved_popup_side(owner: Rect, body: Rect, preferred: PopupSide) -> PopupSide {
    match preferred {
        PopupSide::Above | PopupSide::Below => {
            if body.y + body.h * 0.5 < owner.y + owner.h * 0.5 {
                PopupSide::Above
            } else {
                PopupSide::Below
            }
        }
        PopupSide::Left | PopupSide::Right => {
            if body.x + body.w * 0.5 < owner.x + owner.w * 0.5 {
                PopupSide::Left
            } else {
                PopupSide::Right
            }
        }
    }
}

fn menu_height(rows: usize, separators: usize) -> f32 {
    MENU_PAD * 2.0 + rows as f32 * ROW_HEIGHT + separators as f32 * SECTION_HEIGHT
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    Rect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

/// Build the Always on Top toggle row for `window`: uses a checkmark indicator
/// in the per-window flyout submenu instead of flipping the title wording.
fn always_on_top_row(window: &Window, i18n: &Localizer) -> MenuRow {
    MenuRow {
        label: i18n.text(Message::AlwaysOnTop).to_string(),
        mark: if window.always_on_top {
            LeadingMark::Check
        } else {
            LeadingMark::None
        },
        window_icon: false,
        always_on_top_badge: false,
        submenu: None,
        disabled: false,
        action: MenuAction::SetAlwaysOnTop(window.id, !window.always_on_top),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_shell::component::{POPUP_GAP, place_popup};

    #[test]
    fn popup_centres_above_a_bottom_tile_and_stays_on_screen() {
        let owner = Rect {
            x: 700.0,
            y: 520.0,
            w: 72.0,
            h: 72.0,
        };
        let rect = place_popup(owner, (MENU_WIDTH, 180.0), (800.0, 600.0));
        assert!(rect.x >= POPUP_MARGIN);
        assert!(rect.x + rect.w <= 800.0 - POPUP_MARGIN);
        assert!(rect.y + rect.h <= owner.y - POPUP_GAP);
        assert!(rect.y >= POPUP_MARGIN);
    }

    #[test]
    fn popup_falls_below_a_top_tile() {
        let owner = Rect {
            x: 200.0,
            y: 5.0,
            w: 56.0,
            h: 56.0,
        };
        let rect = place_popup(owner, (MENU_WIDTH, 180.0), (800.0, 600.0));
        assert!(rect.y >= owner.y + owner.h + POPUP_GAP);
    }

    #[test]
    fn unicode_truncation_preserves_character_boundaries() {
        assert_eq!(tessera_shell::component::truncate("窗口操作", 3), "窗口…");
    }

    #[test]
    fn the_menu_body_is_a_legible_painted_popover() {
        let design = Design::dark();
        let body = design.surfaces.for_role(SurfaceRole::Menu);
        assert_eq!(body.radius, design.radii.popover);
        assert_eq!(body.body.components().3, 255);
        assert_eq!(body.border_width, 0.0);
        assert!(body.shadow_alpha > 0.0 && body.shadow_blur > 0.0);

        let frosted = design.with_material(tessera_desktop::settings::Material::Frosted);
        let frosted_body = frosted.surfaces.for_role(SurfaceRole::Menu);
        assert_eq!(frosted_body.border, frosted.colors.popover_border);
        assert!(frosted_body.border_width > 0.0);

        let hc = design.with_contrast(tessera_desktop::settings::Contrast::High);
        let hc_body = hc.surfaces.for_role(SurfaceRole::Menu);
        assert_eq!(hc_body.border, hc.colors.high_contrast_border);
        assert!(hc_body.border_width > 0.0);
    }

    #[test]
    fn appearance_update_replaces_the_design_snapshot() {
        let mut menu = AppMenu::new("test-menu", true);
        assert!(!menu.design.is_light());
        let dark_body = menu.design.surfaces.for_role(SurfaceRole::Menu).body;
        let owner = Rect {
            x: 700.0,
            y: 520.0,
            w: 72.0,
            h: 72.0,
        };
        menu.open("App", None, [WindowId(1)], owner, None);
        assert!(menu.bounds((800.0, 600.0)).is_some());

        let light = Design::light();
        menu.update(ChromeUpdate::Appearance(&light));
        assert!(menu.design.is_light());
        assert_ne!(
            menu.design.surfaces.for_role(SurfaceRole::Menu).body,
            dark_body
        );
        menu.set_design(Design::dark());
        assert!(!menu.design.is_light());
    }

    #[test]
    fn multi_window_menu_exposes_per_window_submenus_and_unified_batch_actions() {
        let i18n = Localizer::new("en-US");
        let mut w1 = Window::new(WindowId(1));
        w1.title = Some("Document A.txt".into());
        w1.state.activated = true;
        w1.always_on_top = true;
        let mut w2 = Window::new(WindowId(2));
        w2.title = Some("Document B.txt".into());
        w2.minimized = true;

        let target = Target {
            _label: "TextEdit".into(),
            entry: Some(Entry {
                id: "textedit.desktop".into(),
                name: "TextEdit".into(),
                exec: Some("textedit".into()),
                ..Entry::default()
            }),
            windows: vec![WindowId(1), WindowId(2)],
            pin_action: Some(PinAction::Unpin("textedit.desktop".into())),
        };
        let (main, submenus) = build_menu_groups(&target, &[&w1, &w2], 0, true, &i18n);
        assert_eq!(main.len(), 4, "Windows | New Window | Options | Lifecycle");
        assert_eq!(main[0].len(), 2);
        assert_eq!(main[0][0].mark, LeadingMark::Check);
        assert!(main[0][0].window_icon);
        assert!(main[0][0].always_on_top_badge);
        assert_eq!(main[0][0].submenu, Some(SubmenuId::Window(WindowId(1))));
        assert_eq!(main[0][0].action, MenuAction::Focus(WindowId(1)));
        assert_eq!(main[0][1].mark, LeadingMark::Minimized);
        assert!(!main[0][1].always_on_top_badge);
        assert_eq!(main[0][1].submenu, Some(SubmenuId::Window(WindowId(2))));

        assert_eq!(main[1][0].label, "New Window");
        assert_eq!(main[2][0].label, "Options");
        assert_eq!(main[2][0].submenu, Some(SubmenuId::Options));

        assert_eq!(main[3].len(), 3);
        assert_eq!(main[3][0].label, "Show All Windows");
        assert_eq!(main[3][1].label, "Minimize All Windows");
        assert_eq!(main[3][2].label, "Close All Windows");

        // Per-window submenu for Window 1 exposes Minimize, Maximize, Always on Top (checked), Close.
        let (_, w1_sub) = submenus
            .iter()
            .find(|(id, _)| *id == SubmenuId::Window(WindowId(1)))
            .expect("window 1 submenu");
        assert_eq!(w1_sub.len(), 2);
        assert_eq!(w1_sub[0][0].label, "Minimize Window");
        assert_eq!(w1_sub[0][1].label, "Maximize Window");
        assert_eq!(w1_sub[0][2].label, "Always on Top");
        assert_eq!(w1_sub[0][2].mark, LeadingMark::Check);
        assert_eq!(
            w1_sub[0][2].action,
            MenuAction::SetAlwaysOnTop(WindowId(1), false)
        );
        assert_eq!(w1_sub[1][0].label, "Close Window");

        // Per-window submenu for minimized Window 2 exposes Restore, Always on Top, Close.
        let (_, w2_sub) = submenus
            .iter()
            .find(|(id, _)| *id == SubmenuId::Window(WindowId(2)))
            .expect("window 2 submenu");
        assert_eq!(w2_sub[0][0].label, "Restore Window");
        assert_eq!(w2_sub[0][1].label, "Always on Top");
        assert_eq!(w2_sub[1][0].label, "Close Window");

        // App-level Options submenu only contains Keep in Dock.
        let (_, options) = submenus
            .iter()
            .find(|(id, _)| *id == SubmenuId::Options)
            .expect("options submenu");
        assert_eq!(options.len(), 1);
        assert_eq!(options[0][0].label, "Keep in Dock");
        assert_eq!(options[0][0].mark, LeadingMark::Check);
    }

    #[test]
    fn minimized_windows_flip_minimize_to_restore_for_single_and_multi() {
        let i18n = Localizer::new("en-US");
        let mut w = Window::new(WindowId(7));
        w.title = Some("Solo".into());
        w.always_on_top = true;

        let target = Target {
            _label: "Solo".into(),
            entry: None,
            windows: vec![WindowId(7)],
            pin_action: Some(PinAction::Pin("solo.desktop".into())),
        };
        let (main, submenus) = build_menu_groups(&target, &[&w], 0, true, &i18n);
        assert_eq!(main.last().unwrap()[1].label, "Minimize Window");
        assert_eq!(main.last().unwrap()[2].label, "Close Window");
        let (_, w_sub) = submenus
            .iter()
            .find(|(id, _)| *id == SubmenuId::Window(WindowId(7)))
            .expect("solo window submenu");
        assert_eq!(w_sub[0][2].label, "Always on Top");
        assert_eq!(w_sub[0][2].mark, LeadingMark::Check);

        // When single window is minimized, Minimize Window becomes Restore Window.
        w.minimized = true;
        let (main_min, _) = build_menu_groups(&target, &[&w], 0, true, &i18n);
        assert_eq!(main_min.last().unwrap()[1].label, "Restore Window");

        // When all windows of a multi-window app are minimized, Restore All Windows is shown.
        let mut w2 = Window::new(WindowId(8));
        w2.title = Some("Duo".into());
        w2.minimized = true;
        let multi_target = Target {
            _label: "Solo".into(),
            entry: None,
            windows: vec![WindowId(7), WindowId(8)],
            pin_action: None,
        };
        let (main_multi_min, _) = build_menu_groups(&multi_target, &[&w, &w2], 0, true, &i18n);
        assert_eq!(
            main_multi_min.last().unwrap()[1].label,
            "Restore All Windows"
        );
        assert_eq!(main_multi_min.last().unwrap()[2].label, "Close All Windows");
    }

    #[test]
    fn submenu_flips_left_when_right_edge_would_overflow() {
        let parent = Rect {
            x: 1680.0,
            y: 600.0,
            w: MENU_WIDTH,
            h: 200.0,
        };
        let trigger = Rect {
            x: 1685.0,
            y: 680.0,
            w: MENU_WIDTH - 10.0,
            h: ROW_HEIGHT,
        };
        let sub = place_submenu(parent, trigger, (SUBMENU_WIDTH, 80.0), (1920.0, 1080.0));
        assert!(sub.x + sub.w <= parent.x);
        assert!(sub.x >= POPUP_MARGIN);
    }

    #[test]
    fn always_on_top_row_checkmark_and_action_flip_with_state() {
        let i18n = Localizer::new("en-US");
        let mut window = Window::new(WindowId(7));

        window.always_on_top = false;
        let row = always_on_top_row(&window, &i18n);
        assert_eq!(row.label, "Always on Top");
        assert_eq!(row.mark, LeadingMark::None);
        assert!(matches!(
            row.action,
            MenuAction::SetAlwaysOnTop(id, true) if id == WindowId(7)
        ));

        window.always_on_top = true;
        let row = always_on_top_row(&window, &i18n);
        assert_eq!(row.label, "Always on Top");
        assert_eq!(row.mark, LeadingMark::Check);
        assert!(matches!(
            row.action,
            MenuAction::SetAlwaysOnTop(id, false) if id == WindowId(7)
        ));
    }

    #[test]
    fn headless_menu_renders_window_and_options_submenus_and_emits_actions() {
        let mut ui = optics_ui::Ui::headless().unwrap();
        let i18n = Localizer::new("en-US");
        let mut menu = AppMenu::new("test-dock-menu", true);
        let owner = Rect {
            x: 600.0,
            y: 700.0,
            w: 56.0,
            h: 56.0,
        };
        let mut w1 = Window::new(WindowId(42));
        w1.title = Some("Notes.txt".into());
        w1.state.activated = true;
        let mut w2 = Window::new(WindowId(43));
        w2.title = Some("Draft.txt".into());
        let windows = [w1, w2];

        menu.open(
            "Notes",
            None,
            [WindowId(42), WindowId(43)],
            owner,
            Some(PinAction::Pin("notes.desktop".into())),
        );

        let mut input = Input::default();
        input.set_display_size(1280.0, 800.0);
        input.set_cursor(628.0, 728.0);
        let mut events = ChromeEvents::default();
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert!(menu.is_open());

        // Hovering Window 2 opens its per-window submenu.
        let w2_row = menu
            .last_submenu_triggers
            .iter()
            .find(|(id, _)| *id == SubmenuId::Window(WindowId(43)))
            .map(|(_, rect)| *rect)
            .expect("window 2 submenu trigger should exist");
        input.set_cursor(w2_row.x + 12.0, w2_row.y + w2_row.h * 0.5);
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(
            menu.open_submenu,
            Some(SubmenuId::Window(WindowId(43))),
            "hovering a window row must open its per-window submenu"
        );
        assert!(menu.last_submenu_rect.is_some());

        // Hovering Options switches to the Options submenu.
        let opt_row = menu
            .last_submenu_triggers
            .iter()
            .find(|(id, _)| *id == SubmenuId::Options)
            .map(|(_, rect)| *rect)
            .expect("Options row should exist");
        input.set_cursor(opt_row.x + 12.0, opt_row.y + opt_row.h * 0.5);
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(menu.open_submenu, Some(SubmenuId::Options));

        // Keyboard Left closes submenu, Down -> Show All Windows, Enter emits toggle_vista.
        menu.key_char(&KeyChar {
            keysym: 0xff51, // Left closes submenu
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        });
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(menu.open_submenu, None);

        menu.key_char(&KeyChar {
            keysym: 0xff54, // Down -> Show All Windows
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        });
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        menu.key_char(&KeyChar {
            keysym: 0xff0d, // Enter
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        });
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert!(
            menu.take_toggle_vista(),
            "Show All Windows must emit toggle_vista"
        );
        assert!(!menu.is_open(), "activating an item must dismiss the menu");
    }

    #[test]
    fn fallback_side_flip_reorients_beak_toward_owner() {
        let mut menu = AppMenu::new("test-flip-menu", true);
        menu.set_side(PopupSide::Above);
        // Owner sits right at the top of the screen, so `Above` cannot fit and
        // `place_popup_side_with_gap` falls back below the owner.
        let top_owner = Rect {
            x: 400.0,
            y: 8.0,
            w: 56.0,
            h: 56.0,
        };
        menu.open("Notes", None, [WindowId(1)], top_owner, None);
        let layout = menu
            .main_callout_layout((1280.0, 800.0))
            .expect("layout present");
        let beak = layout.beak.expect("beak present");
        assert!(
            layout.body.y > top_owner.y + top_owner.h,
            "menu must fall back below the top-edge owner"
        );
        assert_eq!(
            beak.side,
            tessera_design::materials::CalloutBeakSide::Top,
            "beak must flip to Top edge so it points up toward the owner"
        );
    }

    #[test]
    fn hovering_window_row_keeps_keyboard_on_main_menu_until_right_enters_submenu() {
        let mut ui = optics_ui::Ui::headless().unwrap();
        let i18n = Localizer::new("en-US");
        let mut menu = AppMenu::new("test-kbd-submenu", true);
        let owner = Rect {
            x: 600.0,
            y: 700.0,
            w: 56.0,
            h: 56.0,
        };
        let mut w1 = Window::new(WindowId(10));
        w1.title = Some("First".into());
        let mut w2 = Window::new(WindowId(20));
        w2.title = Some("Second".into());
        let windows = [w1, w2];

        menu.open("Editor", None, [WindowId(10), WindowId(20)], owner, None);

        let mut input = Input::default();
        input.set_display_size(1280.0, 800.0);
        input.set_cursor(628.0, 728.0);
        let mut events = ChromeEvents::default();
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });

        // Hover Window 1 -> opens Window 1's submenu, but keyboard focus stays
        // on the main menu (active_sub_row == None).
        let w1_row = menu
            .last_submenu_triggers
            .iter()
            .find(|(id, _)| *id == SubmenuId::Window(WindowId(10)))
            .map(|(_, rect)| *rect)
            .unwrap();
        input.set_cursor(w1_row.x + 12.0, w1_row.y + w1_row.h * 0.5);
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(menu.open_submenu, Some(SubmenuId::Window(WindowId(10))));
        assert_eq!(menu.active_sub_row, None);

        // Pressing Down advances to Window 2 on the main menu (not into Window 1's submenu).
        menu.key_char(&KeyChar {
            keysym: 0xff54, // Down
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        });
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(menu.active_main_row, Some(1));
        assert_eq!(menu.open_submenu, None);

        // Pressing Right enters Window 2's submenu; Down twice reaches Always on Top;
        // Enter sets Always on Top specifically on Window 2.
        menu.key_char(&KeyChar {
            keysym: 0xff53, // Right -> enter Window 2 submenu (row 0 = Minimize)
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        });
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(menu.open_submenu, Some(SubmenuId::Window(WindowId(20))));
        assert_eq!(menu.active_sub_row, Some(0));

        for _ in 0..2 {
            menu.key_char(&KeyChar {
                keysym: 0xff54, // Down -> Maximize -> Always on Top
                ch: None,
                mods: tessera_primitives::input::Mods::default(),
            });
            ui.frame(&input, |f| {
                menu.render(f, &input, &windows, &i18n, &mut events);
            });
        }
        menu.key_char(&KeyChar {
            keysym: 0xff0d, // Enter
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        });
        ui.frame(&input, |f| {
            menu.render(f, &input, &windows, &i18n, &mut events);
        });
        assert_eq!(
            events.window_actions,
            vec![WindowAction::SetAlwaysOnTop(WindowId(20), true)]
        );
        assert!(!menu.is_open());
    }

    #[test]
    fn diagonal_pointer_motion_toward_submenu_preserves_open_submenu() {
        let parent = Rect {
            x: 400.0,
            y: 400.0,
            w: MENU_WIDTH,
            h: 200.0,
        };
        let sub = Rect {
            x: parent.x + parent.w + SUBMENU_GAP,
            y: 406.0,
            w: SUBMENU_WIDTH,
            h: 140.0,
        };
        // Moving diagonally down-right from row 1 toward the bottom of the submenu.
        assert!(aiming_at_submenu(
            (480.0, 420.0),
            (540.0, 448.0),
            parent,
            sub
        ));
        // Moving straight down to the next row is NOT aiming at the submenu.
        assert!(!aiming_at_submenu(
            (480.0, 420.0),
            (480.0, 448.0),
            parent,
            sub
        ));
    }
}
