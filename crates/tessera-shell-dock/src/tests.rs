//! Unit tests for the pure four-edge macOS-style Dock, Hot Zone integration,
//! G2 callout hover label, and context menu (ADR-0254, ADR-0255).

use super::*;
use tessera_desktop::app::{ApplicationTarget, Entry};
use tessera_desktop::hot_zone::{Corner, HotZonePlace, HotZoneTrigger};
use tessera_desktop::window::{SpaceUse, Window, WindowId};
use tessera_shell::component::ChromeCommand;

fn sample_entry(id: &str, name: &str) -> Entry {
    Entry {
        id: id.to_string(),
        name: name.to_string(),
        exec: Some(id.to_string()),
        icon: Some(id.to_string()),
        startup_wm_class: Some(id.to_string()),
        target: ApplicationTarget::External,
        ..Entry::default()
    }
}

fn sample_window(id: u64, app_id: &str, title: &str) -> Window {
    let mut w = Window::new(WindowId(id));
    w.app_id = Some(app_id.to_string());
    w.title = Some(title.to_string());
    w
}

fn collapse_dock_for_maximized(dock: &mut Dock, display: (f32, f32)) {
    dock.set_space_use(SpaceUse::Maximized);
    let was_reduced = dock.reduced_motion;
    dock.reduced_motion = true;
    // Apply the reduced-motion transition and observe the next idle frame.
    for _ in 0..2 {
        dock.step_autohide_motion(0.016, (display.0 * 0.5, display.1 * 0.5), display, false);
    }
    dock.reduced_motion = was_reduced;
}

#[test]
fn dock_declares_edge_only_hot_zone_capability() {
    let dock = Dock::new();
    let cap = dock
        .hot_zone_capability()
        .expect("Dock must advertise HotZoneCapability");
    assert!(!cap.allow_corners);
    assert_eq!(cap.default_trigger, HotZoneTrigger::Hover);
    assert!(!cap.allows(HotZonePlace::corner(Corner::TopLeft)));
    assert!(cap.allows(HotZonePlace::edge_center(DockPosition::Top)));
    assert!(cap.allows(HotZonePlace::edge_center(DockPosition::Bottom)));
    assert!(cap.allows(HotZonePlace::edge_center(DockPosition::Left)));
    assert!(cap.allows(HotZonePlace::edge_center(DockPosition::Right)));
}

#[test]
fn pure_dock_rest_bounds_support_all_four_edges_symmetrically() {
    let display = (1920.0, 1080.0);
    let top = Dock::rest_bounds(4, 4, DockPosition::Top, display);
    let bottom = Dock::rest_bounds(4, 4, DockPosition::Bottom, display);
    let left = Dock::rest_bounds(4, 4, DockPosition::Left, display);
    let right = Dock::rest_bounds(4, 4, DockPosition::Right, display);

    // Top and Bottom are horizontal and identically sized.
    assert_eq!(top.w, bottom.w);
    assert_eq!(top.h, DOCK_PANEL_HEIGHT);
    assert_eq!(top.y, DOCK_EDGE_MARGIN);
    assert_eq!(bottom.y, display.1 - DOCK_PANEL_HEIGHT - DOCK_EDGE_MARGIN);
    assert!((top.x + top.w * 0.5 - display.0 * 0.5).abs() < 0.01);

    // Left and Right are vertical and match the horizontal bar's length.
    assert_eq!(left.h, top.w);
    assert_eq!(left.w, DOCK_PANEL_HEIGHT);
    assert_eq!(right.h, left.h);
    assert_eq!(left.x, DOCK_EDGE_MARGIN);
    assert_eq!(right.x, display.0 - DOCK_PANEL_HEIGHT - DOCK_EDGE_MARGIN);
}

#[test]
fn popup_side_opens_inward_for_all_four_edges() {
    assert_eq!(Dock::popup_side_for(DockPosition::Top), PopupSide::Below);
    assert_eq!(Dock::popup_side_for(DockPosition::Bottom), PopupSide::Above);
    assert_eq!(Dock::popup_side_for(DockPosition::Left), PopupSide::Right);
    assert_eq!(Dock::popup_side_for(DockPosition::Right), PopupSide::Left);
}

#[test]
fn hidden_autohide_dock_has_zero_footprint_and_summons_via_hot_zone_command() {
    let mut dock = Dock::new();
    let display = (1920.0, 1080.0);
    collapse_dock_for_maximized(&mut dock, display);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };

    // Hidden: zero composition, zero pointer capture, no body_rect.
    assert!(!dock.requires_composition());
    assert!(!dock.captures_pointer(960.0, 1078.0, display, &[], &ws));
    assert!(dock.body_rect(display).is_none());
    assert!(!dock.suppresses_edge_hot_zones());

    // Summoned by HotZone command on the Top edge.
    dock.summon(Some(DockPosition::Top));
    assert_eq!(dock.position, DockPosition::Top);
    assert_eq!(dock.autohide_idle, 0.0);
    assert!(!dock.dismiss_latched);
    assert!(dock.anim_active);
}

#[test]
fn fullscreen_silences_dock_completely() {
    let mut dock = Dock::new();
    dock.apply_space_use(SpaceUse::Fullscreen);
    let display = (1920.0, 1080.0);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };

    assert!(!dock.requires_composition());
    assert!(!dock.captures_pointer(960.0, 1060.0, display, &[], &ws));
    assert_eq!(dock.reserved(), Reserved::default());
    assert!(dock.body_rect(display).is_none());
}

#[test]
fn hover_tooltip_is_non_interactive_and_never_captures_pointer() {
    let mut dock = Dock::new();
    dock.position = DockPosition::Bottom;
    let display = (1920.0, 1080.0);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    dock.hover_surface_bounds = Some(Rect {
        x: 900.0,
        y: 940.0,
        w: 120.0,
        h: TOOLTIP_HEIGHT + TOOLTIP_BEAK_HEIGHT,
    });

    // Hover callout labels are purely informational like macOS: they do not
    // intercept pointer events above the Dock bar.
    assert!(!dock.captures_pointer(960.0, 954.0, display, &[], &ws));
}

#[test]
fn open_context_menu_captures_full_output_and_dismisses_on_outside_click_or_modal_dismiss() {
    let mut dock = Dock::new();
    dock.position = DockPosition::Bottom;
    let display = (1920.0, 1080.0);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let owner = Rect {
        x: 932.0,
        y: 1006.0,
        w: 56.0,
        h: 56.0,
    };
    dock.app_menu
        .open("TextEdit", None, [WindowId(1)], owner, None);
    let bounds = dock
        .app_menu
        .bounds(display)
        .expect("open menu must report bounds including beak");
    assert!(
        bounds.y + bounds.h <= owner.y,
        "menu callout + beak must open above a bottom dock icon"
    );
    // While the menu is open, clicks anywhere outside the dock and menu (e.g.
    // the desktop) must be captured by the dock so the menu can dismiss cleanly
    // instead of remaining stuck open.
    assert!(dock.captures_pointer(40.0, 40.0, display, &[], &ws));
    assert_eq!(
        dock.input_region(display, &[], &ws),
        vec![Rect {
            x: 0.0,
            y: 0.0,
            w: display.0,
            h: display.1,
        }]
    );
    tessera_shell_preview::testing::assert_input_region_covers_capture(&dock, display);

    // DismissModal also closes an open context menu.
    let mut events = ChromeEvents::default();
    dock.command(ChromeCommand::DismissModal, &mut events);
    assert!(!dock.app_menu.is_open());
    assert!(events.scene_changed);
    assert!(!dock.captures_pointer(40.0, 40.0, display, &[], &ws));
}

#[test]
fn clicking_desktop_outside_dock_dismisses_open_context_menu_and_retires_damage() {
    let mut ui = optics_ui::Ui::headless().unwrap();
    let i18n = Localizer::new("en-US");
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let mut dock = Dock::new();
    let app = sample_entry("org.tessera.Alpha", "Alpha");
    dock.update_app_catalog(&AppCatalog {
        apps: vec![app.clone()],
        pinned: vec![app],
        icons: IconSet::default(),
        position: DockPosition::Bottom,
    });
    let windows = [sample_window(1, "org.tessera.Alpha", "Doc")];
    dock.update_all_windows(&windows);

    let display = (1280.0, 800.0);
    let owner = Rect {
        x: 612.0,
        y: 726.0,
        w: 56.0,
        h: 56.0,
    };
    dock.app_menu.open(
        "Alpha",
        None,
        [WindowId(1)],
        owner,
        Some(PinAction::Unpin("org.tessera.Alpha".into())),
    );
    dock.menu_tile = Some("app:org.tessera.Alpha".into());

    // Frame 1: menu renders open and claims full-output input_region.
    let mut input = Input::default();
    input.set_display_size(display.0, display.1);
    input.set_cursor(640.0, 750.0);
    let mut events = ChromeEvents::default();
    ui.frame(&input, |f| {
        dock.render(f, &input, &windows, &ws, &i18n, &mut events);
    });
    assert!(dock.app_menu.is_open());
    assert!(dock.captures_pointer(40.0, 40.0, display, &windows, &ws));

    // Frame 2: left-click on the desktop well outside the dock and menu.
    let mut click_input = Input::default();
    click_input.set_display_size(display.0, display.1);
    click_input.set_cursor(40.0, 40.0);
    click_input.set_mouse_down(optics_ui::MouseButton::Left, true);
    click_input.set_mouse_pressed(optics_ui::MouseButton::Left, true);
    let mut events = ChromeEvents::default();
    ui.frame(&click_input, |f| {
        dock.render(f, &click_input, &windows, &ws, &i18n, &mut events);
    });

    assert!(
        !dock.app_menu.is_open(),
        "clicking outside the dock and menu must dismiss the context menu"
    );
    assert!(events.scene_changed);
    assert!(dock.menu_retire_frames > 0);
    assert!(dock.menu_damage_rect.is_some());
    assert!(
        !dock.captures_pointer(40.0, 40.0, display, &windows, &ws),
        "input capture must release the desktop immediately after dismissal"
    );
}

#[test]
fn edge_drag_target_recognizes_all_four_edges() {
    let display = (1920.0, 1080.0);
    assert_eq!(
        Dock::edge_drag_target((960.0, 10.0), display),
        Some(DockPosition::Top)
    );
    assert_eq!(
        Dock::edge_drag_target((960.0, 1070.0), display),
        Some(DockPosition::Bottom)
    );
    assert_eq!(
        Dock::edge_drag_target((10.0, 540.0), display),
        Some(DockPosition::Left)
    );
    assert_eq!(
        Dock::edge_drag_target((1910.0, 540.0), display),
        Some(DockPosition::Right)
    );
    assert_eq!(Dock::edge_drag_target((960.0, 540.0), display), None);
}

#[test]
fn running_windows_fold_into_pinned_app_tile_without_bento_cells() {
    let mut dock = Dock::new();
    let term = sample_entry("org.tessera.Term", "Terminal");
    dock.update_app_catalog(&AppCatalog {
        apps: vec![term.clone()],
        pinned: vec![term],
        icons: IconSet::default(),
        position: DockPosition::Bottom,
    });
    let w1 = sample_window(1, "org.tessera.Term", "Shell 1");
    let w2 = sample_window(2, "org.tessera.Term", "Shell 2");
    let tiles = dock.tiles(&[w1, w2]);
    assert_eq!(tiles.len(), 1);
    assert!(tiles[0].running);
    assert_eq!(tiles[0].windows, vec![WindowId(1), WindowId(2)]);
}

#[test]
fn the_input_region_covers_every_captured_point_on_every_edge() {
    let display = (1280.0, 800.0);
    let catalog = tessera_shell::component::AppCatalog {
        apps: vec![sample_entry("a", "A"), sample_entry("b", "B")],
        pinned: vec![sample_entry("a", "A"), sample_entry("b", "B")],
        ..Default::default()
    };
    for position in [
        DockPosition::Top,
        DockPosition::Bottom,
        DockPosition::Left,
        DockPosition::Right,
    ] {
        let mut dock = Dock::new();
        dock.update(ChromeUpdate::AppCatalog(&catalog));
        dock.position = position;
        tessera_shell_preview::testing::assert_input_region_covers_capture(&dock, display);

        // An open context menu anchored to the dock edge.
        let owner = dock.pointer_bounds(display);
        dock.app_menu.set_side(Dock::popup_side_for(position));
        dock.app_menu.open("A", None, [WindowId(1)], owner, None);
        tessera_shell_preview::testing::assert_input_region_covers_capture(&dock, display);
    }
}

#[test]
fn a_hidden_or_silenced_dock_takes_no_input() {
    let display = (1280.0, 800.0);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let mut hidden = Dock::new();
    collapse_dock_for_maximized(&mut hidden, display);
    assert!(hidden.input_region(display, &[], &ws).is_empty());
    let mut fullscreen = Dock::new();
    fullscreen.apply_space_use(SpaceUse::Fullscreen);
    assert!(fullscreen.input_region(display, &[], &ws).is_empty());
}

#[test]
fn magnified_tile_overshoot_stays_in_input_region_and_keeps_autohide_revealed() {
    let display = (1920.0, 1080.0);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let catalog = tessera_shell::component::AppCatalog {
        apps: vec![sample_entry("a", "A"), sample_entry("b", "B")],
        pinned: vec![sample_entry("a", "A"), sample_entry("b", "B")],
        ..Default::default()
    };
    let mut dock = Dock::new();
    dock.update(ChromeUpdate::AppCatalog(&catalog));
    dock.set_space_use(SpaceUse::Maximized);
    dock.summon(Some(DockPosition::Bottom));
    dock.motion.reveal = SpringState::new(1.0);
    dock.sizes
        .insert("app:a".to_string(), SpringState::new(DOCK_TILE_MAX));

    // A magnified icon rises ~23px above the 74px resting bar (y = 1080 - 78 = 1002).
    // Hovering at y = 988 (inside the magnified icon top, above rest_bounds) must
    // stay captured, stay inside input_region, and keep autohide_idle at 0.
    let rest = dock.pointer_bounds(display);
    let above_rest_in_magnified = (rest.x + rest.w * 0.5, rest.y - 14.0);
    assert!(dock.captures_pointer(
        above_rest_in_magnified.0,
        above_rest_in_magnified.1,
        display,
        &[],
        &ws,
    ));
    tessera_shell_preview::testing::assert_input_region_covers_capture(&dock, display);

    dock.step_autohide_motion(0.016, above_rest_in_magnified, display, false);
    assert_eq!(dock.autohide_idle, 0.0);
    assert!(!dock.dismiss_latched);

    // Tile hit-testing must also accept the magnified icon's upper protrusion.
    let live = dock.live_interactive_bounds(display);
    let icon_rects = vec![
        Rect {
            x: rest.x + DOCK_PAD,
            y: rest.y + DOCK_PANEL_HEIGHT - DOCK_BASELINE_INSET - DOCK_TILE,
            w: DOCK_TILE,
            h: DOCK_TILE,
        },
        Rect {
            x: above_rest_in_magnified.0 - DOCK_TILE_MAX * 0.5,
            y: rest.y + DOCK_PANEL_HEIGHT - DOCK_BASELINE_INSET - DOCK_TILE_MAX,
            w: DOCK_TILE_MAX,
            h: DOCK_TILE_MAX,
        },
    ];
    assert_eq!(
        rendering::hit_test_tiles(above_rest_in_magnified, live, 1.0, &icon_rects, false, None),
        Some(1)
    );
}

#[test]
fn out_of_display_pointer_leave_does_not_latch_retreat_during_reveal() {
    let display = (1920.0, 1080.0);
    let mut dock = Dock::new();
    dock.set_space_use(SpaceUse::Maximized);
    dock.summon(Some(DockPosition::Bottom));
    dock.motion.reveal = SpringState::new(0.5);
    dock.last_cursor = Some((960.0, 1060.0));

    // Simulate `wl_pointer.leave` sentinel (`AWAY = (-10_000, -10_000)`).
    dock.step_autohide_motion(0.016, (-10_000.0, -10_000.0), display, false);
    assert!(
        !dock.dismiss_latched,
        "pointer absence must not be misclassified as a directional retreat swipe"
    );
    assert_eq!(
        dock.last_cursor, None,
        "last_cursor must not be poisoned by out-of-display sentinel coordinates"
    );
}

#[test]
fn dock_cursor_shape_is_default_on_hover_and_grabbing_on_drag() {
    let display = (1920.0, 1080.0);
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let mut dock = Dock::new();

    // Normal hover over the Dock (tiles, gaps, panel, safe corridor) stays Default.
    assert_eq!(
        dock.cursor_shape_at(960.0, 1040.0, display, &[], &ws),
        Some(CursorShape::Default)
    );

    // Pressing without crossing the drag threshold still stays Default.
    dock.press = Some(PressState {
        origin: (960.0, 1040.0),
        target: PressTarget::Panel,
        dragging: false,
        section: DropSection::Pinned,
        insert: None,
        start_position: DockPosition::Bottom,
    });
    assert_eq!(
        dock.cursor_shape_at(960.0, 1040.0, display, &[], &ws),
        Some(CursorShape::Default)
    );

    // Once a drag is active (reordering a tile or repositioning the Dock),
    // the cursor switches to Grabbing.
    dock.press.as_mut().unwrap().dragging = true;
    assert!(dock.painted_regions(&[], display).is_none());
    assert_eq!(
        dock.cursor_shape_at(960.0, 900.0, display, &[], &ws),
        Some(CursorShape::Grabbing)
    );
}

#[test]
fn dock_tiles_use_preloaded_default_icon_without_glyph_fallback() {
    let default_ptr = std::ptr::dangling_mut::<std::ffi::c_void>();
    let mut map = HashMap::new();
    map.insert(
        tessera_shell::component::LAUNCHER_ICON_DARK_KEY.to_string(),
        default_ptr,
    );
    map.insert(
        tessera_shell::component::LAUNCHER_ICON_LIGHT_KEY.to_string(),
        default_ptr,
    );
    let icons = IconSet::from_raw_with_default(map, Some(default_ptr));

    let mut dock = Dock::new();
    dock.update_app_catalog(&AppCatalog {
        apps: Vec::new(),
        pinned: Vec::new(),
        icons,
        position: DockPosition::Bottom,
    });

    // Before the XDG scan completes, a running window resolves straight to the
    // preloaded canonical unknown-app texture instead of None.
    let unknown_win = sample_window(42, "org.example.Unscanned", "Unscanned");
    let tiles = dock.tiles(&[unknown_win]);
    assert_eq!(tiles.len(), 1);
    assert_eq!(tiles[0].icon, Some(default_ptr));
    assert_eq!(
        dock.icons
            .get(tessera_shell::component::LAUNCHER_ICON_DARK_KEY),
        Some(default_ptr)
    );
    assert_eq!(
        dock.icons
            .get(tessera_shell::component::LAUNCHER_ICON_LIGHT_KEY),
        Some(default_ptr)
    );
}

#[test]
fn drag_away_from_dock_enters_remove_with_hysteresis_on_all_four_edges() {
    let display = (1920.0, 1080.0);
    let panel_extent = DOCK_EDGE_MARGIN + DOCK_PANEL_HEIGHT;
    let bottom_rest = Dock::rest_bounds(4, 4, DockPosition::Bottom, display);
    let top_rest = Dock::rest_bounds(4, 4, DockPosition::Top, display);
    let left_rest = Dock::rest_bounds(4, 4, DockPosition::Left, display);
    let right_rest = Dock::rest_bounds(4, 4, DockPosition::Right, display);

    // Bottom dock: inner edge is y = 1080 - 78 = 1002.
    let bottom_inner = display.1 - panel_extent;
    assert!(!DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (960.0, bottom_inner - DRAG_REMOVE_ENTER_DISTANCE + 5.0),
        bottom_rest,
        display,
        false,
    ));
    assert!(DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (960.0, bottom_inner - DRAG_REMOVE_ENTER_DISTANCE - 1.0),
        bottom_rest,
        display,
        false,
    ));
    // Hysteresis keeps Remove active between exit and enter thresholds.
    assert!(DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (960.0, bottom_inner - DRAG_REMOVE_EXIT_DISTANCE - 1.0),
        bottom_rest,
        display,
        true,
    ));
    assert!(!DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (960.0, bottom_inner - DRAG_REMOVE_EXIT_DISTANCE + 5.0),
        bottom_rest,
        display,
        true,
    ));
    // Pushing against the anchored screen bezel beneath the Dock never removes.
    assert!(!DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (960.0, display.1),
        bottom_rest,
        display,
        false,
    ));
    // Dragging slightly past the right end stays in reorder; dragging far past enters Remove.
    assert!(!DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (bottom_rest.x + bottom_rest.w + 20.0, 1040.0),
        bottom_rest,
        display,
        false,
    ));
    assert!(DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (
            bottom_rest.x + bottom_rest.w + DRAG_REMOVE_ENTER_DISTANCE + 1.0,
            1040.0
        ),
        bottom_rest,
        display,
        false,
    ));
    // Diagonal tear-off (60, 80) => hypot 100 enters Remove.
    assert!(DockState::drag_away_to_remove(
        DockPosition::Bottom,
        (bottom_rest.x - 60.0, bottom_inner - 80.5),
        bottom_rest,
        display,
        false,
    ));

    // Top, Left, Right symmetry.
    assert!(DockState::drag_away_to_remove(
        DockPosition::Top,
        (960.0, panel_extent + DRAG_REMOVE_ENTER_DISTANCE + 1.0),
        top_rest,
        display,
        false,
    ));
    assert!(DockState::drag_away_to_remove(
        DockPosition::Left,
        (panel_extent + DRAG_REMOVE_ENTER_DISTANCE + 1.0, 540.0),
        left_rest,
        display,
        false,
    ));
    assert!(DockState::drag_away_to_remove(
        DockPosition::Right,
        (
            display.0 - panel_extent - DRAG_REMOVE_ENTER_DISTANCE - 1.0,
            540.0
        ),
        right_rest,
        display,
        false,
    ));
}

#[test]
fn dragging_pinned_tile_away_and_releasing_removes_it_from_dock() {
    let mut dock = Dock::new();
    let display = (1920.0, 1080.0);
    let a = sample_entry("org.tessera.Alpha", "Alpha");
    let b = sample_entry("org.tessera.Beta", "Beta");
    dock.update_app_catalog(&AppCatalog {
        apps: vec![a.clone(), b.clone()],
        pinned: vec![a, b],
        icons: IconSet::default(),
        position: DockPosition::Bottom,
    });
    let tiles = Dock::frame_tiles(
        &dock.tile_cache,
        &dock.apps,
        &dock.all_apps,
        &dock.icons,
        dock.catalog_revision,
        &dock.all_windows,
        Some("Applications"),
    )
    .clone();
    let n = tiles.len();
    let pinned_count = tiles.iter().filter(|t| t.pinned).count();

    // Arm press on pinned tile "Alpha" (strip index 1) and drag slightly right of
    // the last pinned tile: must stay in Pinned reorder (never silently unpin).
    dock.press = Some(PressState {
        origin: (960.0, 1040.0),
        target: PressTarget::PinnedTile(tiles[1].key.clone()),
        dragging: false,
        section: DropSection::Pinned,
        insert: None,
        start_position: DockPosition::Bottom,
    });
    let mut events = ChromeEvents::default();
    let rest = Dock::rest_bounds(n, pinned_count, DockPosition::Bottom, display);
    let reorder_outcome = dock.handle_press_and_drag(
        &tiles,
        true,
        false,
        (rest.x + rest.w + 15.0, 1040.0),
        display,
        display.0,
        rest.x + rest.w + 15.0,
        n,
        pinned_count,
        &mut events,
    );
    assert_eq!(reorder_outcome.drag_section, Some(DropSection::Pinned));
    // Active drag reports full-output damage so the floating tile & callout repaint cleanly.
    assert!(dock.damage_regions(&[], display).is_none());

    // Now pull far upward into the macOS "Remove" tear-off zone.
    let drag_y =
        display.1 - (DOCK_EDGE_MARGIN + DOCK_PANEL_HEIGHT) - DRAG_REMOVE_ENTER_DISTANCE - 40.0;
    let outcome = dock.handle_press_and_drag(
        &tiles,
        true,
        false,
        (960.0, drag_y),
        display,
        display.0,
        960.0,
        n,
        pinned_count,
        &mut events,
    );
    assert_eq!(outcome.drag_strip, Some(1));
    assert_eq!(outcome.drag_section, Some(DropSection::Remove));

    // Releasing in Remove unpins Alpha, emits dock_reorder with only Beta, and
    // keeps drag_retire_frames armed so the floating icon/callout retire cleanly.
    let release = dock.handle_press_and_drag(
        &tiles,
        false,
        true,
        (960.0, drag_y),
        display,
        display.0,
        960.0,
        n,
        pinned_count,
        &mut events,
    );
    assert!(release.suppress_release_click);
    assert!(release.apps_changed);
    assert!(release.drag_ended);
    assert!(dock.damage_pending());
    assert!(dock.damage_regions(&[], display).is_none());
    assert!(dock.painted_regions(&[], display).is_none());
    assert_eq!(
        dock.take_reorder(),
        Some(vec!["org.tessera.Beta".to_string()])
    );
    assert!(events.scene_changed);
    assert_eq!(dock.apps.len(), 1);
    assert_eq!(dock.apps[0].entry.id, "org.tessera.Beta");
}

#[test]
fn escape_cancels_active_drag_without_removing_app_and_retires_damage() {
    let mut dock = Dock::new();
    let display = (1920.0, 1080.0);
    let a = sample_entry("org.tessera.Alpha", "Alpha");
    dock.update_app_catalog(&AppCatalog {
        apps: vec![a.clone()],
        pinned: vec![a],
        icons: IconSet::default(),
        position: DockPosition::Bottom,
    });
    dock.press = Some(PressState {
        origin: (960.0, 1040.0),
        target: PressTarget::PinnedTile("app:org.tessera.Alpha".to_string()),
        dragging: true,
        section: DropSection::Remove,
        insert: None,
        start_position: DockPosition::Bottom,
    });
    dock.drag_remove_progress = 1.0;

    assert!(dock.captures_keyboard());
    let mut events = ChromeEvents::default();
    dock.key_char(
        &KeyChar {
            keysym: 0xff1b, // Escape
            ch: None,
            mods: tessera_primitives::input::Mods::default(),
        },
        &mut events,
    );
    assert!(dock.press.is_none());
    assert_eq!(dock.drag_remove_progress, 0.0);
    assert_eq!(dock.apps.len(), 1, "Escape must not unpin the app");
    assert!(events.scene_changed);
    assert!(dock.damage_pending());
    assert!(dock.damage_regions(&[], display).is_none());
}

#[test]
fn submenu_close_retires_damage_without_infinite_scene_changed_loop() {
    let mut ui = optics_ui::Ui::headless().unwrap();
    let i18n = Localizer::new("en-US");
    let ws = tessera_desktop::workspace::WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let mut dock = Dock::new();
    let a = sample_entry("org.tessera.Alpha", "Alpha");
    dock.update_app_catalog(&AppCatalog {
        apps: vec![a.clone()],
        pinned: vec![a],
        icons: IconSet::default(),
        position: DockPosition::Bottom,
    });
    let windows = [sample_window(1, "org.tessera.Alpha", "Doc")];
    dock.update_all_windows(&windows);

    let display = (1280.0, 800.0);
    let owner = Rect {
        x: 612.0,
        y: 726.0,
        w: 56.0,
        h: 56.0,
    };
    dock.app_menu.open(
        "Alpha",
        None,
        [WindowId(1)],
        owner,
        Some(PinAction::Unpin("org.tessera.Alpha".into())),
    );
    dock.menu_tile = Some("app:org.tessera.Alpha".into());

    let mut input = Input::default();
    input.set_display_size(display.0, display.1);
    input.set_cursor(640.0, 750.0);
    let mut events = ChromeEvents::default();
    ui.frame(&input, |f| {
        dock.render(f, &input, &windows, &ws, &i18n, &mut events);
    });
    let main_env = dock
        .menu_last_envelope
        .expect("main menu envelope recorded");

    // Open Options submenu via keyboard Right after hovering Options.
    let bounds = dock.app_menu.bounds(display).unwrap();
    input.set_cursor(bounds.x + 20.0, bounds.y + 42.0);
    ui.frame(&input, |f| {
        dock.render(f, &input, &windows, &ws, &i18n, &mut events);
    });
    // Move onto a non-Options row to close submenu if it opened, or explicitly
    // drive via key_char to open & close deterministically.
    dock.app_menu.key_char(&KeyChar {
        keysym: 0xff54, // Down
        ch: None,
        mods: tessera_primitives::input::Mods::default(),
    });
    ui.frame(&input, |f| {
        dock.render(f, &input, &windows, &ws, &i18n, &mut events);
    });
    dock.app_menu.key_char(&KeyChar {
        keysym: 0xff53, // Right -> open Options submenu if on Options
        ch: None,
        mods: tessera_primitives::input::Mods::default(),
    });
    ui.frame(&input, |f| {
        dock.render(f, &input, &windows, &ws, &i18n, &mut events);
    });
    dock.app_menu.key_char(&KeyChar {
        keysym: 0xff51, // Left -> close submenu
        ch: None,
        mods: tessera_primitives::input::Mods::default(),
    });
    ui.frame(&input, |f| {
        dock.render(f, &input, &windows, &ws, &i18n, &mut events);
    });

    // After draining retirement frames with stationary cursor, scene_changed must
    // settle to false and menu_damage_rect must shrink back to main_env.
    for _ in 0..8 {
        events = ChromeEvents::default();
        ui.frame(&input, |f| {
            dock.render(f, &input, &windows, &ws, &i18n, &mut events);
        });
    }
    assert!(
        !events.scene_changed,
        "idle open menu must not emit scene_changed forever after submenu closes"
    );
    assert_eq!(dock.menu_damage_rect, Some(main_env));
}

#[test]
fn tooltip_exit_keeps_ticking_after_pointer_leaves_a_fully_visible_label() {
    let mut dock = Dock::new();
    dock.tooltip_tile = Some("editor".into());
    dock.motion.tooltip_alpha = 1.0;
    assert!(dock.hover_surface_animating());
    for _ in 0..60 {
        dock.motion.advance_tooltip(0., 1. / 60., false);
    }
    assert_eq!(dock.tooltip_alpha(), 0.);
    assert!(!dock.hover_surface_animating());
}

#[test]
fn reveal_settle_repairs_the_strip_once_even_after_a_long_idle() {
    let mut dock = Dock::new();
    dock.reduced_motion = true;
    let display = (1536.0, 960.0);
    for space in [SpaceUse::Maximized, SpaceUse::Available] {
        dock.set_space_use(space);
        dock.step_autohide_motion(0.016, (500.0, 400.0), display, false);
        assert!(dock.damage_pending());
        assert!(dock.requires_composition());
        assert!(
            dock.damage_regions(&[], display)
                .is_some_and(|r| !r.is_empty())
        );
        assert!(!dock.anim_pending());
        // An unrelated event may drive the next preparation seconds later.
        dock.step_autohide_motion(0.016, (500.0, 400.0), display, false);
        assert!(!dock.damage_pending());
        assert_eq!(dock.requires_composition(), space == SpaceUse::Available);
    }
}

#[test]
fn dock_converges_to_zero_composition_and_idle() {
    let display = (1920.0, 1080.0);
    let center = (960.0, 540.0);
    let dt = 1.0 / 60.0;
    let mut shell = tessera_shell::Shell::headless().unwrap();
    shell.add(Box::new(Dock::new()));
    shell.set_space_use(SpaceUse::Maximized);
    tessera_shell_preview::testing::assert_converges_to_idle(
        "Dock(maximized-collapse)",
        &mut shell,
        display,
        center,
        dt,
        180,
    );
    shell.with_component_mut::<Dock, _>(|d| d.summon(Some(DockPosition::Bottom)));
    for _ in 0..20 {
        shell.prepare_frame(&tessera_shell_preview::testing::input_at(
            display,
            dt,
            (960.0, 1040.0),
        ));
        tessera_shell_preview::testing::present(&mut shell);
    }
    assert!(
        shell.requires_composition(),
        "Summoned Dock should be visible"
    );
    shell.key_char(KeyChar {
        keysym: tessera_primitives::input::XKB_KEY_Escape,
        ch: None,
        mods: tessera_primitives::input::Mods::NONE,
    });
    tessera_shell_preview::testing::assert_converges_to_idle(
        "Dock(maximized-dismiss)",
        &mut shell,
        display,
        center,
        dt,
        180,
    );

    shell.with_component_mut::<Dock, _>(|d| d.summon(Some(DockPosition::Bottom)));
    for _ in 0..20 {
        shell.prepare_frame(&tessera_shell_preview::testing::input_at(
            display,
            dt,
            (960.0, 1040.0),
        ));
        tessera_shell_preview::testing::present(&mut shell);
    }
    assert!(
        shell.requires_composition(),
        "Re-summoned Dock should be visible"
    );
    tessera_shell_preview::testing::assert_converges_to_idle(
        "Dock(timeout-collapse)",
        &mut shell,
        display,
        center,
        dt,
        240,
    );
}
