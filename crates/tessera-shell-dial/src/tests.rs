use super::*;
use tessera_shell_echo::{
    center::{EMPTY_LIST_H, LIST_HEADER_H},
    layout as notification,
};

const DISPLAY: (f32, f32) = (1920.0, 1080.0);

/// The reserved band a bottom-docked, non-autohidden dock publishes through
/// `ChromeUpdate::ModalReserved` (`DOCK_PANEL_HEIGHT + DOCK_EDGE_MARGIN = 78`).
fn bottom_dock_reserved() -> Reserved {
    Reserved {
        top: 0,
        bottom: 78,
        left: 0,
        right: 0,
    }
}

impl Dial {
    fn toggle(&mut self, out: &mut ChromeEvents) {
        self.toggle_dial(out);
    }

    fn set_reduced_motion(&mut self, reduced: bool) {
        <Self as Chrome>::update(self, ChromeUpdate::ReducedMotion(reduced));
    }

    /// An open, fully revealed sheet with no motion.
    fn presented_for_test() -> Dial {
        let mut panel = Dial::without_sources();
        panel.set_reduced_motion(true);
        panel.toggle(&mut ChromeEvents::default());
        panel.reveal.snap_to(1.0);
        panel
    }
}

fn key(keysym: u32) -> KeyChar {
    KeyChar {
        keysym,
        ch: None,
        mods: tessera_primitives::input::Mods::NONE,
    }
}

fn escape() -> KeyChar {
    key(tessera_primitives::input::XKB_KEY_Escape)
}

fn no_windows() -> (Vec<Window>, WorkspaceSnapshot) {
    (
        Vec::new(),
        WorkspaceSnapshot {
            outputs: Vec::new(),
        },
    )
}

/// Render one headless frame and present it, so the next frame hit-tests
/// against real geometry.
fn render_headless(
    ui: &mut optics_ui::Ui,
    panel: &mut Dial,
    input: &Input,
    windows: &[Window],
    workspaces: &WorkspaceSnapshot,
    i18n: &Localizer,
    out: &mut ChromeEvents,
) {
    ui.frame(input, |f| {
        panel.render(f, input, windows, workspaces, i18n, out);
    });
    let snap = ui.snapshot().unwrap();
    ui.activate(&snap).unwrap();
}

/// Hover `at` for two frames, then press and release the left button there.
fn click(panel: &mut Dial, ui: &mut optics_ui::Ui, at: (f32, f32), out: &mut ChromeEvents) {
    let (windows, workspaces) = no_windows();
    let i18n = Localizer::default();
    let mut input = Input::new(DISPLAY, 0.016);
    input.set_cursor(at.0, at.1);
    render_headless(ui, panel, &input, &windows, &workspaces, &i18n, out);
    render_headless(ui, panel, &input, &windows, &workspaces, &i18n, out);
    input.set_mouse_down(optics_ui::MouseButton::Left, true);
    input.set_mouse_pressed(optics_ui::MouseButton::Left, true);
    render_headless(ui, panel, &input, &windows, &workspaces, &i18n, out);
    input.set_mouse_down(optics_ui::MouseButton::Left, false);
    input.set_mouse_pressed(optics_ui::MouseButton::Left, false);
    input.set_mouse_released(optics_ui::MouseButton::Left, true);
    render_headless(ui, panel, &input, &windows, &workspaces, &i18n, out);
}

fn centre(rect: Rect) -> (f32, f32) {
    (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}

// ---- lifecycle -------------------------------------------------------------

#[test]
fn toggle_opens_and_closes_the_sheet() {
    let mut panel = Dial::without_sources();
    panel.set_reduced_motion(true);
    assert!(!panel.is_dial_active());
    assert!(!panel.captures_keyboard());

    let mut out = ChromeEvents::default();
    panel.toggle(&mut out);
    panel.advance(0.016);
    assert!(panel.is_dial_active());
    assert!(panel.captures_keyboard());
    assert!(panel.modal_active());
    assert!(panel.requires_composition());
    assert!(panel.captures_pointer(1.0, 1.0, DISPLAY, &[], &no_windows().1));

    panel.toggle(&mut out);
    panel.advance(0.016);
    assert!(!panel.is_dial_active());
    assert!(!panel.captures_keyboard());
    assert!(!panel.captures_pointer(1.0, 1.0, DISPLAY, &[], &no_windows().1));
}

#[test]
fn the_sheet_never_covers_or_occludes_the_desktop() {
    // The sheet floats over the live desktop: it paints no full-output cover,
    // so the compositor never elides the desktop beneath it.
    let panel = Dial::presented_for_test();
    assert!(!panel.paints_opaque_cover());
    assert!(!panel.occludes_desktop());
    assert!(!panel.exclusive_presentation_active());
}

#[test]
fn reveal_eases_instead_of_snapping_without_reduced_motion() {
    let mut panel = Dial::without_sources();
    panel.toggle(&mut ChromeEvents::default());
    panel.advance(0.016);
    let early = panel.reveal();
    assert!(
        early > 0.0 && early < 1.0,
        "reveal moves gradually: {early}"
    );
    for _ in 0..120 {
        panel.advance(0.016);
    }
    assert!((panel.reveal() - 1.0).abs() < 1e-3);
}

#[test]
fn reduced_motion_snaps_reveal_to_its_target() {
    let mut panel = Dial::without_sources();
    panel.set_reduced_motion(true);
    panel.toggle(&mut ChromeEvents::default());
    panel.advance(0.016);
    assert_eq!(panel.reveal(), 1.0);
}

#[test]
fn the_retirement_window_is_bounded_after_close() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.toggle(&mut out);
    let mut retiring = 0;
    for _ in 0..600 {
        panel.advance(0.016);
        if panel.damage_pending() {
            retiring += 1;
        }
    }
    assert!(retiring > 0, "the vacated pixels are repaired");
    assert!(retiring <= usize::from(RETIRE_FRAMES));
    assert!(!panel.damage_pending());
    assert!(!panel.anim_pending());
    assert!(!panel.requires_composition());
}

#[test]
fn closing_clears_latches_that_would_keep_the_sheet_animating() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.tip = Some((Tip::Power, panel.sheet.card));
    panel.kbd_backlight_preview = Some(2);
    panel.session_open = true;
    panel.key_char(&escape(), &mut out); // peels the session strip
    panel.key_char(&escape(), &mut out); // closes
    assert!(!panel.open);
    for _ in 0..600 {
        panel.advance(0.016);
    }
    assert!(
        !panel.anim_pending(),
        "no stale latch keeps a closed sheet ticking"
    );
    assert!(!panel.damage_pending());
}

#[test]
fn a_fullscreen_window_closes_the_sheet() {
    let mut panel = Dial::presented_for_test();
    panel.update(ChromeUpdate::SpaceUse(
        tessera_desktop::window::SpaceUse::Fullscreen,
    ));
    assert!(!panel.open);
}

// ---- geometry and damage -----------------------------------------------------

fn resolved(panel: &mut Dial) -> SheetLayout {
    panel.reserved = bottom_dock_reserved();
    panel.resolve_sheet(DISPLAY)
}

#[test]
fn damage_is_the_sheet_footprint_never_the_whole_output() {
    let mut panel = Dial::presented_for_test();
    resolved(&mut panel);
    let regions = panel
        .damage_regions(&[], DISPLAY)
        .expect("the sheet always states its footprint");
    let covered: f32 = regions.iter().map(|rect| rect.w * rect.h).sum();
    assert!(
        covered < DISPLAY.0 * DISPLAY.1 * 0.5,
        "a right-anchored sheet repaints well under half the output: {covered}"
    );
    {
        let card = panel.sheet.card;
        assert_eq!(regions.len(), 1);
        assert!(
            regions.iter().any(|rect| rect.x <= card.x
                && rect.y <= card.y
                && rect.x + rect.w >= card.x + card.w
                && rect.y + rect.h >= card.y + card.h),
            "{card:?} is covered"
        );
    }
    assert_eq!(
        panel.pointer_damage_regions(1.0, 1.0, DISPLAY, &[], &no_windows().1),
        Some(regions)
    );
}

#[test]
fn an_inactive_sheet_states_no_damage() {
    let panel = Dial::without_sources();
    assert_eq!(panel.damage_regions(&[], DISPLAY), None);
}

#[test]
fn the_sheet_stays_clear_of_the_dock_band() {
    let mut panel = Dial::presented_for_test();
    panel.status.volume = Some(40);
    panel.status.brightness = Some(60);
    panel.status.kbd_brightness = Some(50);
    let sheet = resolved(&mut panel);
    let floor = DISPLAY.1 - bottom_dock_reserved().bottom as f32;
    assert!(sheet.card.y + sheet.card.h <= floor);
}

#[test]
fn fader_rows_exist_only_for_hardware_that_answered() {
    let mut panel = Dial::presented_for_test();
    let bare = panel.controls_natural_height();
    panel.status.volume = Some(40);
    let with_sound = panel.controls_natural_height();
    assert_eq!(
        with_sound - bare,
        FADER_H + FADER_PAD * 2.0 + layout::SECTION_GAP
    );
    panel.status.brightness = Some(60);
    assert_eq!(panel.controls_natural_height() - with_sound, FADER_H);
}

#[test]
fn a_full_main_page_fits_a_1080p_output_unscrolled() {
    let mut panel = Dial::presented_for_test();
    panel.status.volume = Some(40);
    panel.status.brightness = Some(60);
    panel.status.microphone_volume = Some(70);
    panel.status.kbd_brightness = Some(50);
    panel.test_cells = tray_cells(3);
    let natural = panel.controls_natural_height();
    let sheet = resolved(&mut panel);
    assert_eq!(sheet.card.h, natural, "every control is visible at once");
}

#[test]
fn backlights_share_a_row_only_when_both_controls_fit() {
    let mut panel = Dial::presented_for_test();
    panel.status.brightness = Some(60);
    let single = resolved(&mut panel).card.h;
    panel.status.kbd_brightness = Some(50);
    assert_eq!(resolved(&mut panel).card.h, single);
    panel.status.kbd_brightness_levels = Some(4);
    assert_eq!(resolved(&mut panel).card.h, single);
    assert_eq!(
        panel.resolve_sheet((360.0, 1080.0)).card.h,
        single + FADER_H
    );
    panel.status.kbd_brightness_levels = Some(5);
    assert_eq!(resolved(&mut panel).card.h, single + FADER_H);
}

fn first_level_y(card: Rect) -> f32 {
    card.y
        + layout::CARD_PAD
        + HEADER_H
        + TILE_H * 2.0
        + TILE_GAP
        + layout::SECTION_GAP * 2.0
        + FADER_PAD
        + FADER_H * 0.5
}

#[test]
fn audio_rows_keep_mute_level_and_device_picker_independent() {
    for microphone in [false, true] {
        let mut panel = Dial::presented_for_test();
        panel.status.volume = Some(45);
        panel.status.microphone_volume = Some(30);
        panel.status.audio_outputs = vec![
            test_output("Speaker", true),
            test_output("Headphones", false),
        ];
        panel.status.audio_inputs =
            vec![test_input("Built-in", true), test_input("Headset", false)];
        let card = resolved(&mut panel).card;
        let mut ui = optics_ui::Ui::headless().unwrap();
        let y = first_level_y(card) + if microphone { FADER_H } else { 0.0 };
        let mut out = ChromeEvents::default();
        click(&mut panel, &mut ui, (card.x + 38.0, y), &mut out);
        assert_eq!(
            out.system_actions,
            [if microphone {
                SystemAction::ToggleMicrophoneMute
            } else {
                SystemAction::ToggleMute
            }]
        );
        out.system_actions.clear();
        click(&mut panel, &mut ui, (card.x + 200.0, y), &mut out);
        assert!(!out.system_actions.is_empty());
        assert!(out.system_actions.iter().all(|action| matches!(
            (microphone, action),
            (true, SystemAction::SetMicrophoneVolume { .. })
                | (false, SystemAction::SetVolume { .. })
        )));
        assert_eq!(panel.page, Page::Main);
        out.system_actions.clear();
        // Clicking the percentage reading itself is inert; only the trailing chevron opens the picker.
        click(&mut panel, &mut ui, (card.x + card.w - 72.0, y), &mut out);
        assert!(out.system_actions.is_empty());
        assert_eq!(panel.page, Page::Main);
        click(&mut panel, &mut ui, (card.x + card.w - 36.0, y), &mut out);
        assert!(out.system_actions.is_empty());
        assert_eq!(
            panel.page,
            if microphone {
                Page::Microphone
            } else {
                Page::Sound
            }
        );
    }
}

#[test]
fn compact_keyboard_steps_commit_the_selected_hardware_level() {
    let mut panel = Dial::presented_for_test();
    panel.status.brightness = Some(45);
    panel.status.kbd_brightness = Some(0);
    panel.status.kbd_brightness_levels = Some(4);
    let card = resolved(&mut panel).card;
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    click(
        &mut panel,
        &mut ui,
        (card.x + 300.0, first_level_y(card)),
        &mut out,
    );
    assert_eq!(
        out.system_actions,
        [SystemAction::SetKeyboardBrightness { level: 67 }]
    );
}

#[test]
fn compact_backlights_have_independent_hit_targets() {
    let mut panel = Dial::presented_for_test();
    panel.status.brightness = Some(60);
    panel.status.kbd_brightness = Some(50);
    let card = resolved(&mut panel).card;
    let mut ui = optics_ui::Ui::headless().unwrap();
    let y = first_level_y(card);
    let mut out = ChromeEvents::default();
    click(&mut panel, &mut ui, (card.x + 87.0, y), &mut out);
    assert!(matches!(
        out.system_actions.as_slice(),
        [SystemAction::SetBrightness { .. }, ..]
    ));
    assert!(
        out.system_actions
            .iter()
            .all(|action| matches!(action, SystemAction::SetBrightness { .. }))
    );
    out.system_actions.clear();
    click(&mut panel, &mut ui, (card.x + 276.0, y), &mut out);
    assert!(!out.system_actions.is_empty());
    assert!(
        out.system_actions
            .iter()
            .all(|action| matches!(action, SystemAction::SetKeyboardBrightness { .. }))
    );
}

#[test]
fn notifications_grow_their_card_until_the_output_caps_it() {
    let mut panel = Dial::presented_for_test();
    resolved(&mut panel);
    let empty = panel.echo.natural_height(DISPLAY.1);
    push_notifications(&panel, 2);
    let two = panel.echo.natural_height(DISPLAY.1);
    assert_eq!(
        two - empty,
        notification::HEIGHT * 2.0 + notification::GAP - EMPTY_LIST_H
    );
    panel.present(Sheet::Echo, false, &mut ChromeEvents::default());
    push_notifications(&panel, 60);
    let sheet = resolved(&mut panel);
    assert!(sheet.card.y + sheet.card.h <= DISPLAY.1);
}

fn push_notifications(panel: &Dial, count: usize) {
    let mut queue = panel.echo.queue.lock().unwrap();
    for index in 0..count {
        queue.push(
            format!("Summary {index}"),
            "Body line one\nBody line two",
            Some("org.example.App".into()),
            index as u64,
        );
    }
}

fn tray_cells(count: usize) -> Vec<SniCell> {
    (0..count)
        .map(|index| SniCell {
            key: format!("test.tray.{index}"),
            title: format!("Item {index}"),
            has_menu: true,
            item_is_menu: false,
            textured: false,
        })
        .collect()
}

#[test]
fn only_the_tray_is_pinned_below_the_scrolling_content() {
    let area = Rect {
        x: 10.0,
        y: 100.0,
        w: 348.0,
        h: 500.0,
    };
    let (content, tray) = presentation::controls::split_tray_row(area, true);
    let tray = tray.expect("a tray with items gets a row");
    assert_eq!(tray.y + tray.h, area.y + area.h);
    assert_eq!(tray.h, TRAY_ROW_H);
    assert_eq!(content.y + content.h, tray.y - layout::SECTION_GAP);
    let (content, tray) = presentation::controls::split_tray_row(area, false);
    assert!(tray.is_none());
    assert_eq!(content.h, area.h);
}

// ---- pages and keyboard ------------------------------------------------------

#[test]
fn escape_peels_menu_then_strip_then_page_then_sheet() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Bluetooth, &mut out);
    panel.session_open = true;
    panel.menu_open_for = Some("test.tray.0".into());

    panel.key_char(&escape(), &mut out);
    assert_eq!(panel.menu_open_for, None);
    assert!(panel.session_open);

    panel.key_char(&escape(), &mut out);
    assert!(!panel.session_open);
    assert_eq!(panel.page, Page::Bluetooth);

    panel.key_char(&escape(), &mut out);
    assert_eq!(panel.page, Page::Main);
    assert!(panel.open);

    panel.key_char(&escape(), &mut out);
    assert!(!panel.open);
}

#[test]
fn entering_a_page_starts_its_scan_and_leaving_cast_stops_discovery() {
    let mut panel = Dial::presented_for_test();
    panel.set_reduced_motion(false);
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Wifi, &mut out);
    assert_eq!(out.system_actions, vec![SystemAction::ScanWifi]);

    out.system_actions.clear();
    panel.show_page(Page::Cast, &mut out);
    assert_eq!(out.system_actions, vec![SystemAction::ScanCast]);
    assert!(
        !panel.scan_animating(),
        "a request alone does not confirm discovery"
    );

    out.system_actions.clear();
    panel.close(&mut out);
    assert_eq!(out.system_actions, vec![SystemAction::StopCastDiscovery]);
    assert!(!panel.scan_animating());
    assert_eq!(panel.page, Page::Main);
}

#[test]
fn reopening_always_starts_on_the_main_page() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Sound, &mut out);
    panel.toggle(&mut out);
    panel.toggle(&mut out);
    assert_eq!(panel.page, Page::Main);
}

#[test]
fn wifi_passphrase_typing_connects_and_leaving_the_page_drops_it() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Wifi, &mut out);
    out.system_actions.clear();
    panel.wifi_input_ssid = Some("TestNet".into());
    let typed = |c: char| KeyChar {
        keysym: c as u32,
        ch: Some(c),
        mods: tessera_primitives::input::Mods::NONE,
    };
    for c in "abc".chars() {
        panel.key_char(&typed(c), &mut out);
    }
    panel.key_char(&key(tessera_primitives::input::XKB_KEY_BackSpace), &mut out);
    assert_eq!(panel.wifi_input_field.text(), "ab");
    panel.key_char(&key(tessera_primitives::input::XKB_KEY_Return), &mut out);
    assert_eq!(
        out.system_actions,
        vec![SystemAction::ConnectWifi {
            ssid: "TestNet".into(),
            passphrase: Some("ab".into()),
        }]
    );

    panel.open_wifi_passphrase("Other".into());
    panel.wifi_input_field.set_text("half");
    panel.wifi_show_password = true;
    panel.wifi_expanded_ssid = Some("Other".into());
    panel.show_page(Page::Main, &mut out);
    assert_eq!(panel.wifi_input_ssid, None);
    assert_eq!(panel.wifi_expanded_ssid, None);
    assert!(panel.wifi_input_field.is_empty());
    assert!(!panel.wifi_show_password);
}

#[test]
fn wifi_passphrase_caret_blinks_resets_on_input_and_respects_reduced_motion() {
    let mut panel = Dial::presented_for_test();
    panel.set_reduced_motion(false);
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Wifi, &mut out);
    panel.page_reveal.snap_to(1.0);
    panel.open_wifi_passphrase("TestNet".into());

    assert!(
        panel.anim_pending(),
        "open passphrase field blinks its caret"
    );
    assert_eq!(presentation::wifi::wifi_caret_alpha(0.0, false), 1.0);
    assert_eq!(presentation::wifi::wifi_caret_alpha(0.75, false), 0.0);

    // Advance into the off phase, then type: caret resets immediately to solid.
    panel.advance(0.75);
    assert_eq!(
        presentation::wifi::wifi_caret_alpha(panel.wifi_caret_phase, false),
        0.0
    );
    panel.key_char(
        &KeyChar {
            keysym: b'x' as u32,
            ch: Some('x'),
            mods: tessera_primitives::input::Mods::NONE,
        },
        &mut out,
    );
    assert_eq!(panel.wifi_caret_phase, 0.0);
    assert_eq!(
        presentation::wifi::wifi_caret_alpha(panel.wifi_caret_phase, false),
        1.0
    );

    // Arrow-key cursor movement also resets the blink phase and edits at cursor.
    panel.advance(0.75);
    panel.key_char(&key(tessera_primitives::input::XKB_KEY_Left), &mut out);
    assert!(panel.wifi_caret_phase < 0.05);
    assert_eq!(
        presentation::wifi::wifi_caret_alpha(panel.wifi_caret_phase, false),
        1.0
    );
    assert_eq!(panel.wifi_input_field.cursor_byte(), 0);
    panel.key_char(
        &KeyChar {
            keysym: b'a' as u32,
            ch: Some('a'),
            mods: tessera_primitives::input::Mods::NONE,
        },
        &mut out,
    );
    assert_eq!(panel.wifi_input_field.text(), "ax");

    // Reduced motion keeps the caret solid and stops background ticks.
    panel.reduced_motion = true;
    panel.advance(0.75);
    assert_eq!(
        presentation::wifi::wifi_caret_alpha(panel.wifi_caret_phase, true),
        1.0
    );
    assert!(!panel.anim_pending());

    // Closing the prompt stops blinking even with reduced motion off.
    panel.reduced_motion = false;
    panel.clear_wifi_passphrase();
    assert!(!panel.anim_pending());
}

#[test]
fn wifi_passphrase_show_password_button_toggles_visibility_and_renders() {
    use tessera_desktop::system::{WifiLinkState, WifiNetwork, WifiSecurity};

    let mut panel = Dial::presented_for_test();
    panel.set_reduced_motion(false);
    panel.status.wifi_enabled = Some(true);
    panel.status.wifi_state = WifiLinkState::Disconnected;
    panel.status.wifi_networks = vec![WifiNetwork {
        ssid: "SecretNet".into(),
        signal_bars: 3,
        security: WifiSecurity::WpaPsk,
        is_connected: false,
        is_saved: false,
        auto_connect: false,
        frequency_mhz: Some(2437),
    }];
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Wifi, &mut out);
    panel.page_reveal.snap_to(1.0);
    panel.open_wifi_passphrase("SecretNet".into());
    panel.wifi_input_field.set_text("hunter2");

    let mut ui = optics_ui::Ui::headless().unwrap();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();

    // First frame lays out the passphrase drawer and its show-password button.
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    assert!(!panel.wifi_show_password);
    assert!(panel.text_input_state().is_some());
    assert!(panel.text_input_state().unwrap().surrounding_text.is_none());

    // Click the show-password eye button (found by its accessibility label).
    let snap = ui.snapshot().unwrap();
    let toggle_rect = snap
        .accessibility_nodes()
        .iter()
        .find(|n| n.name.as_deref() == Some("Show password"))
        .expect("Show password toggle button must be rendered")
        .bounds;
    click(&mut panel, &mut ui, centre(toggle_rect), &mut out);
    assert!(
        panel.wifi_show_password,
        "clicking eye button reveals password"
    );

    // Next frame should switch the button label to "Hide password".
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    assert!(
        snap.accessibility_nodes()
            .iter()
            .any(|n| n.name.as_deref() == Some("Hide password")),
        "button label switches to Hide password when revealed"
    );

    // Clicking inside the passphrase field resets the caret blink phase.
    panel.advance(0.75);
    assert_eq!(
        presentation::wifi::wifi_caret_alpha(panel.wifi_caret_phase, false),
        0.0
    );
    let field_rect = snap
        .accessibility_nodes()
        .iter()
        .find(|n| n.name.as_deref() == Some("Wi-Fi password"))
        .expect("Wi-Fi password field must be rendered")
        .bounds;
    click(
        &mut panel,
        &mut ui,
        (field_rect.x + 1.0, field_rect.y + field_rect.h * 0.5),
        &mut out,
    );
    assert!(panel.wifi_caret_phase < 0.05);
    assert_eq!(
        presentation::wifi::wifi_caret_alpha(panel.wifi_caret_phase, false),
        1.0
    );
    assert_eq!(panel.wifi_input_field.cursor_byte(), 0);
    assert_eq!(
        ui.cursor_hint(),
        optics_ui::CursorHint::Text,
        "hovering the passphrase text area requests an I-beam cursor"
    );

    // A second quick click at the same spot double-clicks to select all.
    click(
        &mut panel,
        &mut ui,
        (field_rect.x + 1.0, field_rect.y + field_rect.h * 0.5),
        &mut out,
    );
    assert_eq!(panel.wifi_input_field.selection_range(), 0.."hunter2".len());

    // Under reduced motion, toggling Show/Hide password still marks `rebuild`
    // so the frame repaints immediately without waiting for more input.
    panel.set_reduced_motion(true);
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    assert!(!panel.anim_pending());
    let snap = ui.snapshot().unwrap();
    let hide_rect = snap
        .accessibility_nodes()
        .iter()
        .find(|n| n.name.as_deref() == Some("Hide password"))
        .expect("Hide password button present")
        .bounds;
    click(&mut panel, &mut ui, centre(hide_rect), &mut out);
    assert!(!panel.wifi_show_password);
    assert!(
        panel.anim_pending(),
        "toggling password visibility under reduced motion must schedule a repaint"
    );
}

#[test]
fn wifi_detail_page_toggles_power_and_expands_connected_network_actions() {
    use tessera_desktop::system::{WifiLinkState, WifiNetwork, WifiSecurity};

    let mut panel = Dial::presented_for_test();
    panel.status.wifi_enabled = Some(true);
    panel.status.wifi_state = WifiLinkState::Connected;
    panel.status.wifi_ssid = Some("杭创营OPC（东区）".into());
    panel.status.wifi_networks = vec![
        WifiNetwork {
            ssid: "杭创营OPC（东区）".into(),
            signal_bars: 4,
            security: WifiSecurity::WpaPsk,
            is_connected: true,
            is_saved: true,
            auto_connect: true,
            frequency_mhz: Some(5745),
        },
        WifiNetwork {
            ssid: "Office-5G".into(),
            signal_bars: 3,
            security: WifiSecurity::WpaPsk,
            is_connected: false,
            is_saved: true,
            auto_connect: false,
            frequency_mhz: Some(5180),
        },
        WifiNetwork {
            ssid: "Guest-Open".into(),
            signal_bars: 2,
            security: WifiSecurity::Open,
            is_connected: false,
            is_saved: false,
            auto_connect: false,
            frequency_mhz: Some(2437),
        },
    ];

    let mut out = ChromeEvents::default();
    panel.show_page(Page::Wifi, &mut out);
    out.system_actions.clear();

    let card = resolved(&mut panel).card;
    let mut ui = optics_ui::Ui::headless().unwrap();

    let body_top = card.y + layout::CARD_PAD;
    // Header right-most control is the 44px power switch.
    let switch_at = (card.x + card.w - layout::CARD_PAD - 22.0, body_top + 18.0);
    click(&mut panel, &mut ui, switch_at, &mut out);
    assert_eq!(
        out.system_actions,
        vec![SystemAction::SetWifi { enabled: false }]
    );
    out.system_actions.clear();

    // First row below header (36px + 10px gap) is the connected network.
    let first_row_y = body_top + 36.0 + 10.0 + 27.0;
    click(
        &mut panel,
        &mut ui,
        (card.x + layout::CARD_PAD + 80.0, first_row_y),
        &mut out,
    );
    assert_eq!(
        panel.wifi_expanded_ssid.as_deref(),
        Some("杭创营OPC（东区）")
    );
    assert!(out.system_actions.is_empty());

    // Inline action drawer sits immediately below the 54px row (+ 6px gap);
    // first pill on the left is Disconnect.
    let drawer_y = body_top + 36.0 + 10.0 + 54.0 + 6.0 + 19.0;
    click(
        &mut panel,
        &mut ui,
        (card.x + layout::CARD_PAD + 40.0, drawer_y),
        &mut out,
    );
    assert_eq!(out.system_actions, vec![SystemAction::DisconnectWifi]);
    assert_eq!(panel.wifi_expanded_ssid, None);
}

#[test]
fn bluetooth_detail_page_disconnect_does_not_click_through_to_connect() {
    use tessera_desktop::system::{BluetoothDevice, BluetoothKind, BluetoothLinkState};

    let mut panel = Dial::presented_for_test();
    panel.status.bluetooth_enabled = Some(true);
    panel.status.bluetooth_state = BluetoothLinkState::Idle;
    panel.status.bluetooth_devices = vec![
        BluetoothDevice {
            address: "AA:BB:CC:DD:EE:01".into(),
            name: "Sony WH-1000XM5".into(),
            kind: BluetoothKind::Audio,
            connected: true,
            paired: true,
            trusted: true,
        },
        BluetoothDevice {
            address: "AA:BB:CC:DD:EE:02".into(),
            name: "MX Master 3S".into(),
            kind: BluetoothKind::Input,
            connected: false,
            paired: true,
            trusted: true,
        },
    ];

    let mut out = ChromeEvents::default();
    panel.show_page(Page::Bluetooth, &mut out);
    out.system_actions.clear();

    let card = resolved(&mut panel).card;
    let mut ui = optics_ui::Ui::headless().unwrap();

    let body_top = card.y + layout::CARD_PAD;
    // Click connected device row -> expands inline action drawer (no connect emitted).
    let first_row_y = body_top + 36.0 + 10.0 + 27.0;
    click(
        &mut panel,
        &mut ui,
        (card.x + layout::CARD_PAD + 80.0, first_row_y),
        &mut out,
    );
    assert_eq!(
        panel.bluetooth_expanded_address.as_deref(),
        Some("AA:BB:CC:DD:EE:01")
    );
    assert!(out.system_actions.is_empty());

    // Click Disconnect in drawer -> emits ONLY DisconnectBluetooth, never ConnectBluetooth.
    let drawer_y = body_top + 36.0 + 10.0 + 54.0 + 6.0 + 19.0;
    click(
        &mut panel,
        &mut ui,
        (card.x + layout::CARD_PAD + 40.0, drawer_y),
        &mut out,
    );
    assert_eq!(
        out.system_actions,
        vec![SystemAction::DisconnectBluetooth {
            address: "AA:BB:CC:DD:EE:01".into(),
        }]
    );
    assert_eq!(panel.bluetooth_expanded_address, None);

    // Leaving Page::Bluetooth clears expanded state.
    panel.bluetooth_expanded_address = Some("AA:BB:CC:DD:EE:02".into());
    panel.show_page(Page::Main, &mut out);
    assert_eq!(panel.bluetooth_expanded_address, None);
}

#[test]
fn escape_cancels_the_passphrase_prompt_before_the_page() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Wifi, &mut out);
    panel.wifi_input_ssid = Some("TestNet".into());
    panel.key_char(&escape(), &mut out);
    assert_eq!(panel.wifi_input_ssid, None);
    assert_eq!(panel.page, Page::Wifi);
}

#[test]
fn request_system_confirm_dedupes_while_one_is_pending() {
    let mut panel = Dial::presented_for_test();
    let mut out = ChromeEvents::default();
    panel.request_system_confirm(SystemAction::PowerOff, &mut out);
    panel.request_system_confirm(SystemAction::Reboot, &mut out);
    assert_eq!(out.system_actions, vec![SystemAction::PowerOff]);
    panel.close(&mut out);
    assert_eq!(panel.power_pending_confirm, None);
}

// ---- preferences -------------------------------------------------------------

#[test]
fn the_scheme_toggle_waits_for_preferences_and_keeps_the_rest() {
    let mut panel = Dial::without_sources();
    assert!(
        panel.color_scheme_toggle(true).is_none(),
        "flipping defaults would reset the user's other preferences"
    );
    let mut snapshot = tessera_desktop::settings::SettingsSnapshot::default();
    snapshot.preferences.font_name = "Inter 11".into();
    snapshot.preferences.color_scheme = tessera_desktop::settings::ColorScheme::Dark;
    panel.update(ChromeUpdate::Settings(&snapshot));
    let Some(tessera_desktop::settings::SettingsAction::SetDesktopPreferences { preferences }) =
        panel.color_scheme_toggle(true)
    else {
        panic!("a snapshot enables the toggle");
    };
    assert_eq!(
        preferences.color_scheme,
        tessera_desktop::settings::ColorScheme::Light
    );
    assert_eq!(preferences.font_name, "Inter 11");
}

// ---- pointer interactions ----------------------------------------------------

/// The header buttons sit right-aligned in the controls card's header row.
fn header_button(panel: &Dial, index: usize) -> Rect {
    let card = panel.sheet.card;
    let inner_x = card.x + layout::CARD_PAD;
    let inner_w = card.w - layout::CARD_PAD * 2.0;
    let buttons_w = HEADER_BUTTON * 3.0 + 12.0;
    Rect {
        x: inner_x + inner_w - buttons_w + index as f32 * (HEADER_BUTTON + 6.0),
        y: card.y + layout::CARD_PAD + (HEADER_H - HEADER_BUTTON) * 0.5,
        w: HEADER_BUTTON,
        h: HEADER_BUTTON,
    }
}

#[test]
fn the_gear_opens_the_settings_application_and_closes_the_sheet() {
    let mut panel = Dial::presented_for_test();
    resolved(&mut panel);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let gear = centre(header_button(&panel, 0));
    click(&mut panel, &mut ui, gear, &mut out);
    let entry = out.spawn.expect("the gear launches Settings");
    assert_eq!(entry.id, tessera_desktop::app::settings_app::DESKTOP_ID);
    assert_eq!(entry.exec.as_deref(), Some("tessera-settings"));
    assert!(!panel.open);
}

#[test]
fn the_power_button_discloses_the_session_strip() {
    let mut panel = Dial::presented_for_test();
    resolved(&mut panel);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let power = centre(header_button(&panel, 2));
    click(&mut panel, &mut ui, power, &mut out);
    assert!(panel.session_open);
    assert!(panel.open);
    assert!(out.system_actions.is_empty(), "disclosure is not an action");
}

#[test]
fn header_avatar_ring_stays_inside_card_clip_bounds() {
    let mut panel = Dial::presented_for_test();
    let sheet = resolved(&mut panel);
    let inner = Rect {
        x: sheet.card.x + layout::CARD_PAD,
        y: sheet.card.y + layout::CARD_PAD,
        w: (sheet.card.w - layout::CARD_PAD * 2.0).max(1.0),
        h: (sheet.card.h - layout::CARD_PAD * 2.0).max(1.0),
    };
    let header = Rect {
        h: HEADER_H,
        ..inner
    };
    let (cx, cy) = Dial::avatar_center(header);
    let half_outer = (AVATAR_RING_SIZE + AVATAR_RING_STROKE) * 0.5;

    assert!(
        cx - half_outer >= inner.x,
        "avatar ring left edge ({}) must not extend past inner clip left ({})",
        cx - half_outer,
        inner.x
    );
    assert!(
        cy - half_outer >= inner.y,
        "avatar ring top edge ({}) must not extend past inner clip top ({})",
        cy - half_outer,
        inner.y
    );
    assert!(
        cy + half_outer <= header.y + header.h,
        "avatar ring bottom edge ({}) must fit inside the header row ({})",
        cy + half_outer,
        header.y + header.h
    );
}

#[test]
fn a_press_outside_the_cards_dismisses_and_inside_does_not() {
    let mut panel = Dial::presented_for_test();
    resolved(&mut panel);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let card = panel.sheet.card;
    // Inside the card, on the header's text (no control there).
    click(
        &mut panel,
        &mut ui,
        (
            card.x + layout::CARD_PAD + AVATAR_SLOT + 30.0,
            card.y + 30.0,
        ),
        &mut out,
    );
    assert!(panel.open, "a press on the card is not a dismissal");
    click(&mut panel, &mut ui, (40.0, 40.0), &mut out);
    assert!(!panel.open, "a press on the desktop dismisses the sheet");
}

#[test]
fn clear_all_dismisses_every_notification_in_order() {
    let mut panel = Dial::presented_for_test();
    panel.present(Sheet::Echo, false, &mut ChromeEvents::default());
    push_notifications(&panel, 3);
    let sheet = resolved(&mut panel);
    let ids: Vec<u64> = panel.echo.snapshot().iter().map(|n| n.id).collect();
    let card = sheet.card;
    let header_y = card.y;
    let button = (
        card.x + card.w - layout::CARD_PAD - 24.0,
        header_y + LIST_HEADER_H * 0.5,
    );
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    click(&mut panel, &mut ui, button, &mut out);
    assert_eq!(out.dismissed_notifications, ids);
    assert!(panel.open, "clearing is not a dismissal of the sheet");
}

#[test]
fn stacked_history_reaches_the_oldest_message_and_dismisses_only_that_message() {
    let mut panel = Dial::presented_for_test();
    push_notifications(&panel, 12);
    let mut out = ChromeEvents::default();
    panel.present(Sheet::Echo, false, &mut out);
    let card = resolved(&mut panel).card;
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut input = Input::new(DISPLAY, 0.016);
    input
        .set_cursor(card.x + 100.0, card.y + 100.0)
        .set_scroll(0.0, -20.0);
    let (windows, workspaces) = no_windows();
    render_headless(
        &mut ui,
        &mut panel,
        &input,
        &windows,
        &workspaces,
        &Localizer::default(),
        &mut out,
    );
    assert_eq!(panel.echo.scroll, 7.0);
    panel.key_char(&key(tessera_primitives::input::XKB_KEY_Up), &mut out);
    assert_eq!(panel.echo.scroll, 6.0);
    panel.key_char(&key(tessera_primitives::input::XKB_KEY_Down), &mut out);
    let y = card.y
        + LIST_HEADER_H
        + notification::GAP
        + 4.0 * (notification::HEIGHT + notification::GAP)
        + notification::HEIGHT * 0.5;
    click(&mut panel, &mut ui, (card.x + card.w - 28.0, y), &mut out);
    assert_eq!(out.dismissed_notifications, [0]);
    panel.echo.queue.lock().unwrap().dismiss(0);
    click(&mut panel, &mut ui, (card.x + 80.0, y), &mut out);
    assert_eq!(panel.echo.scroll, 6.0);
    assert_eq!(out.dismissed_notifications, [0]);
    panel.close(&mut out);
    panel.present(Sheet::Echo, false, &mut out);
    assert_eq!(panel.echo.scroll, 0.0);
}

#[test]
fn app_labels_read_like_names() {
    use tessera_shell_echo::card::app_label;
    assert_eq!(app_label("org.gnome.Nautilus.desktop"), "Nautilus");
    assert_eq!(app_label("firefox"), "firefox");
    assert_eq!(app_label("org.example."), "org.example.");
}

// ---- ported: tray paging, sound and input intents, subtitles -----------------

fn paged_shelf_fixture(count: usize) -> (Rect, Vec<SniCell>) {
    use crate::tray_shelf::shelf_width;
    let anchor = Rect {
        x: 48.0,
        y: 300.0,
        w: shelf_width(2),
        h: TRAY_CELL + TRAY_PAD * 2.0,
    };
    let cells = (0..count)
        .map(|index| SniCell {
            key: format!("test.tray.{index}"),
            title: format!("Item {index}"),
            has_menu: true,
            item_is_menu: false,
            textured: false,
        })
        .collect();
    (anchor, cells)
}

#[test]
fn an_oversized_tray_paginates_instead_of_hiding_items() {
    // [INV-CHROME-03]: no scroll viewport. [INV-CHROME-07]: paging is bounded
    // and reversible. Six items in a two-slot lane are reached through whole
    // pages, and every item appears on exactly one page.
    use crate::tray_shelf::shelf_layout;
    let (anchor, cells) = paged_shelf_fixture(6);
    let layout = shelf_layout(anchor, cells.len(), 0);
    assert_eq!(layout.slots, 2, "the fixture is a two-slot lane");
    assert!(layout.paged, "six items in two slots must paginate");
    assert_eq!(layout.pages, 6, "one item per page beside the chevrons");

    let mut seen = Vec::new();
    for page in 0..layout.pages {
        let page_layout = shelf_layout(anchor, cells.len(), page);
        assert_eq!(page_layout.has_previous(), page > 0);
        assert_eq!(page_layout.has_next(), page + 1 < layout.pages);
        for slot in page_layout.page_slots() {
            if let crate::tray_shelf::ShelfSlot::Item(index) = slot {
                seen.push(cells[index].key.clone());
            }
        }
    }
    assert_eq!(seen.len(), cells.len(), "every item is reachable once");
    assert!(seen.iter().all(|key| cells.iter().any(|c| &c.key == key)));
}

#[test]
fn pressing_the_next_chevron_turns_the_page_and_the_last_page_goes_no_further() {
    // [INV-CHROME-07] end to end: the chevrons are real pressables whose
    // reachability comes from the layout. A pure-function test cannot prove the
    // wiring — it needs a real frame and a real pointer sequence.
    use crate::tray_shelf::shelf_layout;
    let display = (1280.0, 720.0);
    let (anchor, cells) = paged_shelf_fixture(6);
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.set_reduced_motion(true);
    let mut out = ChromeEvents::default();
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut input = Input::new(display, 0.05);
    let i18n = Localizer::default();

    let frame =
        |ui: &mut optics_ui::Ui, panel: &mut Dial, input: &Input, out: &mut ChromeEvents| {
            ui.frame(input, |f| {
                panel.render_tray_shelf_cells(f, anchor, &cells, 1.0, input.cursor(), &i18n);
            });
            let snap = ui.snapshot().unwrap();
            ui.activate(&snap).unwrap();
            let _ = out;
        };
    let press =
        |ui: &mut optics_ui::Ui, panel: &mut Dial, input: &mut Input, out: &mut ChromeEvents| {
            input.set_mouse_down(optics_ui::MouseButton::Left, true);
            input.set_mouse_pressed(optics_ui::MouseButton::Left, true);
            frame(ui, panel, input, out);
            input.set_mouse_down(optics_ui::MouseButton::Left, false);
            input.set_mouse_pressed(optics_ui::MouseButton::Left, false);
            input.set_mouse_released(optics_ui::MouseButton::Left, true);
            frame(ui, panel, input, out);
            input.set_mouse_released(optics_ui::MouseButton::Left, false);
        };

    let first = shelf_layout(anchor, cells.len(), 0);
    let next = first.slot_rect(first.visible_slots() - 1);
    let (next_x, next_y) = (next.x + next.w * 0.5, next.y + next.h * 0.5);

    // Two frames so the pressable has last-frame geometry to hit-test.
    input.set_cursor(next_x, next_y);
    frame(&mut ui, &mut panel, &input, &mut out);
    frame(&mut ui, &mut panel, &input, &mut out);
    assert_eq!(panel.tray_page, 0, "nothing turns before the press");
    assert_eq!(
        panel.tray_shelf.map(|shelf| shelf.page),
        Some(0),
        "the renderer must cache the resolved layout"
    );

    press(&mut ui, &mut panel, &mut input, &mut out);
    assert_eq!(panel.tray_page, 1, "the next chevron turns the page");

    // The last page's next chevron is disabled: pressing it is inert. Walk to
    // the end first.
    let pages = first.pages;
    for expected in 2..pages {
        let layout = shelf_layout(anchor, cells.len(), panel.tray_page);
        let next = layout.slot_rect(layout.visible_slots() - 1);
        input.set_cursor(next.x + next.w * 0.5, next.y + next.h * 0.5);
        frame(&mut ui, &mut panel, &input, &mut out);
        frame(&mut ui, &mut panel, &input, &mut out);
        press(&mut ui, &mut panel, &mut input, &mut out);
        assert_eq!(panel.tray_page, expected);
    }
    assert_eq!(panel.tray_page, pages - 1, "the walk ends on the last page");

    // One more press on the (now disabled) trailing chevron does nothing.
    let last = shelf_layout(anchor, cells.len(), panel.tray_page);
    assert!(!last.has_next(), "the last page has no next");
    let next = last.slot_rect(last.visible_slots() - 1);
    input.set_cursor(next.x + next.w * 0.5, next.y + next.h * 0.5);
    frame(&mut ui, &mut panel, &input, &mut out);
    frame(&mut ui, &mut panel, &input, &mut out);
    press(&mut ui, &mut panel, &mut input, &mut out);
    assert_eq!(
        panel.tray_page,
        pages - 1,
        "a disabled chevron must not overshoot the last page"
    );
}

#[test]
fn pressing_the_previous_chevron_turns_back_and_the_first_page_goes_no_further() {
    // [INV-CHROME-07]: paging is *reversible*. The leading chevron must return
    // to the page the trailing one left, and stop at the first page.
    use crate::tray_shelf::shelf_layout;
    let display = (1280.0, 720.0);
    let (anchor, cells) = paged_shelf_fixture(6);
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.set_reduced_motion(true);
    panel.tray_page = 3;
    let mut out = ChromeEvents::default();
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut input = Input::new(display, 0.05);
    let i18n = Localizer::default();

    let frame =
        |ui: &mut optics_ui::Ui, panel: &mut Dial, input: &Input, out: &mut ChromeEvents| {
            ui.frame(input, |f| {
                panel.render_tray_shelf_cells(f, anchor, &cells, 1.0, input.cursor(), &i18n);
            });
            let snap = ui.snapshot().unwrap();
            ui.activate(&snap).unwrap();
            let _ = out;
        };
    let press_at = |ui: &mut optics_ui::Ui,
                    panel: &mut Dial,
                    input: &mut Input,
                    out: &mut ChromeEvents,
                    at: Rect| {
        input.set_cursor(at.x + at.w * 0.5, at.y + at.h * 0.5);
        frame(ui, panel, input, out);
        frame(ui, panel, input, out);
        input.set_mouse_down(optics_ui::MouseButton::Left, true);
        input.set_mouse_pressed(optics_ui::MouseButton::Left, true);
        frame(ui, panel, input, out);
        input.set_mouse_down(optics_ui::MouseButton::Left, false);
        input.set_mouse_pressed(optics_ui::MouseButton::Left, false);
        input.set_mouse_released(optics_ui::MouseButton::Left, true);
        frame(ui, panel, input, out);
        input.set_mouse_released(optics_ui::MouseButton::Left, false);
    };

    // Back from page 3 to page 0, one chevron press each.
    for expected in (0..3).rev() {
        let layout = shelf_layout(anchor, cells.len(), panel.tray_page);
        assert!(layout.has_previous());
        press_at(
            &mut ui,
            &mut panel,
            &mut input,
            &mut out,
            layout.slot_rect(0),
        );
        assert_eq!(panel.tray_page, expected, "the previous chevron steps back");
    }

    // The first page's leading chevron is disabled.
    let first = shelf_layout(anchor, cells.len(), 0);
    assert!(!first.has_previous());
    press_at(
        &mut ui,
        &mut panel,
        &mut input,
        &mut out,
        first.slot_rect(0),
    );
    assert_eq!(
        panel.tray_page, 0,
        "a disabled chevron must not go below the first page"
    );
}

#[test]
fn an_item_on_a_later_page_still_activates_and_opens_its_menu() {
    // The chevron tests prove the pager turns; they say nothing about whether
    // the items it turned *to* are still real pressables. A page whose items
    // were drawn but not hit-testable would be the pager's worst failure: the
    // lane shows the icon and refuses the click.
    use crate::tray_shelf::shelf_layout;
    let display = (1280.0, 720.0);
    let (anchor, cells) = paged_shelf_fixture(6);
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.set_reduced_motion(true);
    panel.tray_page = 2;
    let mut out = ChromeEvents::default();
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut input = Input::new(display, 0.05);
    let i18n = Localizer::default();

    let frame =
        |ui: &mut optics_ui::Ui, panel: &mut Dial, input: &Input, out: &mut ChromeEvents| {
            ui.frame(input, |f| {
                panel.render_tray_shelf_cells(f, anchor, &cells, 1.0, input.cursor(), &i18n);
            });
            let snap = ui.snapshot().unwrap();
            ui.activate(&snap).unwrap();
            let _ = out;
        };

    // Page 2: one item, bracketed by both chevrons.
    let layout = shelf_layout(anchor, cells.len(), 2);
    assert_eq!(layout.first_item, 2);
    let item_slot = layout.slot_rect(layout.first_item_slot());
    assert_eq!(
        layout.slot_at(layout.first_item_slot()),
        Some(crate::tray_shelf::ShelfSlot::Item(2)),
        "slot 1 of a paged page is the first item, not a chevron"
    );
    let (x, y) = (
        item_slot.x + item_slot.w * 0.5,
        item_slot.y + item_slot.h * 0.5,
    );

    // Two frames so the pressable has last-frame geometry to hit-test.
    input.set_cursor(x, y);
    frame(&mut ui, &mut panel, &input, &mut out);
    frame(&mut ui, &mut panel, &input, &mut out);
    assert_eq!(panel.tray_page, 2, "the fixture starts on page 2");
    assert_eq!(panel.menu_open_for, None, "nothing opens before the press");

    // Right-click must reach the item on this page and open its popover.
    input.set_mouse_down(optics_ui::MouseButton::Right, true);
    input.set_mouse_pressed(optics_ui::MouseButton::Right, true);
    frame(&mut ui, &mut panel, &input, &mut out);
    input.set_mouse_down(optics_ui::MouseButton::Right, false);
    input.set_mouse_pressed(optics_ui::MouseButton::Right, false);
    input.set_mouse_released(optics_ui::MouseButton::Right, true);
    frame(&mut ui, &mut panel, &input, &mut out);
    input.set_mouse_released(optics_ui::MouseButton::Right, false);

    assert_eq!(
        panel.menu_open_for.as_deref(),
        Some(cells[2].key.as_str()),
        "an item on a later page is still a live pressable"
    );
    assert_eq!(
        panel.menu_path,
        [0],
        "the first submenu must follow the root"
    );
    // ...and the popover it opened is anchored to that item's own cell, not to
    // the lane's corner or to the leading chevron.
    assert!(
        panel.menu_owner.x >= item_slot.x - 1.0 && panel.menu_owner.x <= item_slot.x + item_slot.w,
        "the popover anchors to the pressed cell: {:?} vs {item_slot:?}",
        panel.menu_owner
    );
}

#[test]
fn a_page_that_stops_existing_falls_back_to_a_real_one() {
    // Items leave all the time (a tray client exits). The shelf must never be
    // stranded on a page the pile no longer has — that would be an empty lane
    // with live chevrons.
    use crate::tray_shelf::shelf_layout;
    let (anchor, cells) = paged_shelf_fixture(6);
    let layout = shelf_layout(anchor, cells.len(), 9);
    assert_eq!(layout.page, layout.pages - 1, "the page index clamps");

    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.set_reduced_motion(true);
    panel.tray_page = 5;
    let out = ChromeEvents::default();
    let mut ui = optics_ui::Ui::headless().unwrap();
    let input = Input::new((1280.0, 720.0), 0.05);
    let i18n = Localizer::default();

    // Only two items remain: one page, no pager.
    ui.frame(&input, |f| {
        panel.render_tray_shelf_cells(f, anchor, &cells[..2], 1.0, input.cursor(), &i18n);
    });
    let snap = ui.snapshot().unwrap();
    ui.activate(&snap).unwrap();
    let _ = out;

    assert_eq!(
        panel.tray_page, 0,
        "a vanished page resolves to the only one"
    );
    let resolved = panel.tray_shelf.expect("the renderer caches the layout");
    assert!(!resolved.paged);
    assert_eq!(resolved.page_slots().len(), 2);
}

#[test]
fn a_tray_menu_that_scrolled_to_another_page_is_dismissed() {
    // A popover anchored to a cell that is no longer drawn would float over the
    // wrong icon. Turning the page must dismiss it, not re-anchor it to
    // whatever now occupies that slot.
    let (anchor, cells) = paged_shelf_fixture(6);
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.set_reduced_motion(true);
    panel.menu_open_for = Some(cells[0].key.clone());
    let mut ui = optics_ui::Ui::headless().unwrap();
    let input = Input::new((1280.0, 720.0), 0.05);
    let i18n = Localizer::default();

    // Page 0 draws item 0; the menu keeps its anchor.
    ui.frame(&input, |f| {
        panel.render_tray_shelf_cells(f, anchor, &cells, 1.0, input.cursor(), &i18n);
    });
    let snap = ui.snapshot().unwrap();
    ui.activate(&snap).unwrap();
    assert_eq!(panel.menu_open_for.as_deref(), Some(cells[0].key.as_str()));

    // Page 2 does not draw item 0 any more.
    panel.tray_page = 2;
    ui.frame(&input, |f| {
        panel.render_tray_shelf_cells(f, anchor, &cells, 1.0, input.cursor(), &i18n);
    });
    let snap = ui.snapshot().unwrap();
    ui.activate(&snap).unwrap();
    assert!(
        panel.menu_open_for.is_none(),
        "a popover whose cell left the page must close"
    );
}

#[test]

fn clicking_an_output_row_names_that_output_and_never_the_default() {
    // The row's intent is the server node name of the row the user pressed.
    // Clicking the row that is already default produces nothing: re-writing
    // the same key would raise a reading for a state that did not change
    // (ADR-0215).
    let current = tessera_desktop::system::AudioOutput {
        name: "alsa_output.speaker".into(),
        description: "Built-in Speaker".into(),
        kind: tessera_desktop::system::AudioOutputKind::Speaker,
        is_default: true,
    };
    let other = tessera_desktop::system::AudioOutput {
        name: "bluez_output.AA.1".into(),
        description: "EDIFIER W830NB".into(),
        kind: tessera_desktop::system::AudioOutputKind::Bluetooth,
        is_default: false,
    };
    assert_eq!(
        Dial::audio_output_intent(&other),
        Some(SystemAction::SetAudioOutput {
            name: "bluez_output.AA.1".into(),
        })
    );
    assert_eq!(Dial::audio_output_intent(&current), None);
}

#[test]
fn clicking_a_profile_row_names_device_and_profile_and_never_the_active_one() {
    let active = tessera_desktop::system::AudioProfile {
        name: "a2dp-sink".into(),
        description: "High Fidelity Playback (A2DP Sink, codec SBC)".into(),
        is_active: true,
    };
    let other = tessera_desktop::system::AudioProfile {
        name: "headset-head-unit".into(),
        description: "Headset Head Unit (HSP/HFP, codec MSBC)".into(),
        is_active: false,
    };
    assert_eq!(
        Dial::audio_profile_intent("bluez_card.AA", &other),
        Some(SystemAction::SetAudioProfile {
            device: "bluez_card.AA".into(),
            profile: "headset-head-unit".into(),
        })
    );
    assert_eq!(Dial::audio_profile_intent("bluez_card.AA", &active), None);

    let with_profiles = SystemStatus {
        audio_outputs: vec![tessera_desktop::system::AudioOutput {
            name: "alsa_output.speaker".into(),
            description: "Speaker".into(),
            kind: tessera_desktop::system::AudioOutputKind::Speaker,
            is_default: true,
        }],
        audio_devices: vec![tessera_desktop::system::AudioDevice {
            name: "bluez_card.AA".into(),
            description: "EDIFIER W830NB".into(),
            kind: tessera_desktop::system::AudioOutputKind::Bluetooth,
            profiles: vec![active, other],
        }],
        ..SystemStatus::default()
    };
    assert!(Dial::audio_output_disclosure_visible(&with_profiles));

    let mut panel = Dial::presented_for_test();
    let baseline = panel.audio_content_height_for(false);
    panel.status = with_profiles;
    assert!(panel.audio_content_height_for(false) > baseline);
}

#[test]
fn clicking_an_input_row_names_that_input_and_never_the_default() {
    // The input half of the same rule (ADR-0216): the row's intent is the
    // server node name of the row the user pressed, and pressing the current
    // default produces nothing.
    let current = tessera_desktop::system::AudioInput {
        name: "alsa_input.builtin".into(),
        description: "Built-in Microphone".into(),
        kind: tessera_desktop::system::AudioInputKind::BuiltIn,
        is_default: true,
    };
    let other = tessera_desktop::system::AudioInput {
        name: "bluez_input.AA.1".into(),
        description: "WH-1000XM5".into(),
        kind: tessera_desktop::system::AudioInputKind::Bluetooth,
        is_default: false,
    };
    assert_eq!(
        Dial::audio_input_intent(&other),
        Some(SystemAction::SetAudioInput {
            name: "bluez_input.AA.1".into(),
        })
    );
    assert_eq!(Dial::audio_input_intent(&current), None);
}

#[test]
fn the_microphone_fader_reads_capture_state_not_just_level() {
    // The page's reading is the server's link graph, not a level: a muted
    // microphone and a microphone being recorded are different facts, and the
    // banner is driven by the second one only (ADR-0216).
    let idle = SystemStatus {
        microphone_volume: Some(70),
        microphone_muted: false,
        microphone_active: false,
        ..SystemStatus::default()
    };
    assert!(!idle.microphone_active);
    let capturing = SystemStatus {
        microphone_active: true,
        ..idle.clone()
    };
    assert!(capturing.microphone_active);
    // The two states a `SystemStatus` can express are independent: a muted
    // microphone can still be held open by a client, and chrome must be able to
    // say both.
    let muted_but_capturing = SystemStatus {
        microphone_muted: true,
        microphone_active: true,
        ..idle
    };
    assert!(muted_but_capturing.microphone_muted && muted_but_capturing.microphone_active);
}

#[test]
fn the_sound_fader_offers_the_output_page_only_when_there_is_a_choice() {
    // The disclosure is driven by the inventory, not by a fixed chrome
    // constant. No inventory means no sound server answered, and a single
    // output leaves nothing to pick: both would open a page that cannot change
    // anything (ADR-0215).
    let output = |name: &str, is_default: bool| tessera_desktop::system::AudioOutput {
        name: name.into(),
        description: name.into(),
        kind: tessera_desktop::system::AudioOutputKind::Speaker,
        is_default,
    };
    let with = |outputs: Vec<tessera_desktop::system::AudioOutput>| SystemStatus {
        audio_outputs: outputs,
        ..SystemStatus::default()
    };

    assert!(!Dial::audio_output_disclosure_visible(&with(Vec::new())));
    assert!(!Dial::audio_output_disclosure_visible(&with(vec![output(
        "alsa_output.speaker",
        true
    )])));
    assert!(Dial::audio_output_disclosure_visible(&with(vec![
        output("alsa_output.speaker", true),
        output("bluez_output.AA.1", false),
    ])));

    // Capture controls have their own entry point.
    let microphone_only = SystemStatus {
        audio_outputs: vec![output("alsa_output.speaker", true)],
        microphone_volume: Some(70),
        ..SystemStatus::default()
    };
    assert!(!Dial::audio_output_disclosure_visible(&microphone_only));
    // No server at all still hides it: there is nothing behind the chevron.
    assert!(!Dial::audio_output_disclosure_visible(
        &SystemStatus::default()
    ));

    // Both states must also paint: the page is reachable from a stale
    // snapshot, so an empty inventory has to render its "unavailable" body
    // rather than panic on the missing rows.
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    let mut out = ChromeEvents::default();
    let windows = Vec::new();
    let workspaces = WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let i18n = Localizer::default();
    let input = Input::new((1920.0, 1080.0), 0.05);
    let mut ui = optics_ui::Ui::headless().unwrap();

    panel.page = Page::Sound;
    panel.status.audio_outputs = vec![
        output("alsa_output.speaker", true),
        output("bluez_output.AA.1", false),
    ];
    render_headless(
        &mut ui,
        &mut panel,
        &input,
        &windows,
        &workspaces,
        &i18n,
        &mut out,
    );

    out.system_actions.clear();
    panel.status.audio_outputs.clear();
    render_headless(
        &mut ui,
        &mut panel,
        &input,
        &windows,
        &workspaces,
        &i18n,
        &mut out,
    );
    assert!(
        !out.system_actions
            .iter()
            .any(|action| matches!(action, SystemAction::SetAudioOutput { .. })),
        "an empty inventory cannot name an output"
    );
}

fn test_output(name: &str, is_default: bool) -> tessera_desktop::system::AudioOutput {
    tessera_desktop::system::AudioOutput {
        name: name.into(),
        description: name.into(),
        kind: tessera_desktop::system::AudioOutputKind::Speaker,
        is_default,
    }
}

fn test_input(name: &str, is_default: bool) -> tessera_desktop::system::AudioInput {
    tessera_desktop::system::AudioInput {
        name: name.into(),
        description: name.into(),
        kind: tessera_desktop::system::AudioInputKind::BuiltIn,
        is_default,
    }
}

#[test]
fn each_audio_disclosure_depends_only_on_its_own_inventory() {
    for (outputs, inputs) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
        let mut panel = Dial::presented_for_test();
        panel.status.volume = Some(65);
        panel.status.microphone_volume = Some(80);
        panel.status.audio_outputs = vec![
            test_output("Speaker", true),
            test_output("Headphones", false),
        ];
        panel.status.audio_outputs.truncate(outputs);
        panel.status.audio_inputs =
            vec![test_input("Built-in", true), test_input("Headset", false)];
        panel.status.audio_inputs.truncate(inputs);
        let mut ui = optics_ui::Ui::headless().unwrap();
        let (windows, ws) = no_windows();
        let i18n = Localizer::default();
        render_headless(
            &mut ui,
            &mut panel,
            &Input::new(DISPLAY, 0.016),
            &windows,
            &ws,
            &i18n,
            &mut ChromeEvents::default(),
        );
        let snap = ui.snapshot().unwrap();
        let nodes = snap.accessibility_nodes();
        for (message, count) in [(Message::Output, outputs), (Message::Inputs, inputs)] {
            assert_eq!(
                nodes
                    .iter()
                    .any(|node| node.role == optics_ui::A11yRole::Button
                        && node.name.as_deref() == Some(i18n.text(message))),
                count > 1
            );
        }
        let sliders: Vec<_> = nodes
            .iter()
            .filter(|n| n.role == optics_ui::A11yRole::Slider)
            .collect();
        assert_eq!(sliders[0].bounds.w, sliders[1].bounds.w);
    }
}

#[test]
fn audio_pages_isolate_controls_and_measure_only_their_own_devices() {
    let output = test_output;
    let input = test_input;
    let states = [
        // No sound server, but something is somehow capturing: the banner must
        // still paint above an empty body.
        SystemStatus {
            microphone_active: true,
            ..SystemStatus::default()
        },
        SystemStatus {
            audio_outputs: vec![output("Speaker", true), output("Headphones", false)],
            audio_inputs: vec![
                input("Built-in Microphone", true),
                input("Headset Microphone", false),
            ],
            volume: Some(65),
            microphone_volume: Some(80),
            ..SystemStatus::default()
        },
        // The ordinary live case: two outputs, two inputs, capture in progress.
        SystemStatus {
            audio_outputs: vec![output("alsa_output.speaker", true), output("hdmi", false)],
            audio_inputs: vec![input("alsa_input.builtin", true), input("usb", false)],
            microphone_volume: Some(60),
            microphone_active: true,
            ..SystemStatus::default()
        },
        // A device can disappear while the picker is open.
        SystemStatus {
            audio_outputs: vec![output("alsa_output.speaker", true)],
            audio_inputs: vec![input("alsa_input.builtin", true)],
            microphone_volume: Some(0),
            microphone_muted: true,
            microphone_active: true,
            ..SystemStatus::default()
        },
        // No sound server at all.
        SystemStatus::default(),
    ];

    let windows = Vec::new();
    let workspaces = WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let i18n = Localizer::default();
    let input_state = Input::new((1920.0, 1080.0), 0.05);
    let mut ui = optics_ui::Ui::headless().unwrap();

    for state in states {
        for page in [Page::Sound, Page::Microphone] {
            let mut panel = Dial::without_sources();
            panel.open = true;
            panel.reveal.snap_to(1.0);
            panel.page = page;
            panel.status = state.clone();
            let mut out = ChromeEvents::default();
            render_headless(
                &mut ui,
                &mut panel,
                &input_state,
                &windows,
                &workspaces,
                &i18n,
                &mut out,
            );
            let snap = ui.snapshot().unwrap();
            let nodes = snap.accessibility_nodes();
            assert!(
                nodes
                    .iter()
                    .all(|n| n.role != optics_ui::A11yRole::ScrollArea)
            );
            let input = page == Page::Microphone;
            let level = if input {
                state.microphone_volume
            } else {
                state.volume
            };
            let sliders: Vec<_> = nodes
                .iter()
                .filter(|n| n.role == optics_ui::A11yRole::Slider)
                .collect();
            assert_eq!(sliders.len(), usize::from(level.is_some()));
            if let Some(slider) = sliders.first() {
                assert_eq!(
                    slider.name.as_deref(),
                    Some(if input { "Microphone" } else { "Sound" })
                );
            }
            let devices = state
                .audio_outputs
                .iter()
                .map(|d| (false, &d.description))
                .chain(state.audio_inputs.iter().map(|d| (true, &d.description)));
            let mut bottom = None;
            for (capture, description) in devices {
                let row = nodes
                    .iter()
                    .find(|n| n.name.as_deref() == Some(description));
                assert_eq!(row.is_some(), capture == input, "{page:?} {description}");
                if let Some(row) = row {
                    bottom = Some(row.bounds.y + row.bounds.h);
                    assert!(
                        (row.bounds.w - (panel.sheet.card.w - 2.0 * layout::CARD_PAD)).abs() < 0.5
                    );
                }
            }
            if let Some(bottom) = bottom {
                let card = panel.sheet.card;
                assert!((card.y + card.h - bottom - layout::CARD_PAD).abs() < 0.5);
            }
            assert!(out.system_actions.is_empty());
        }
    }
}

#[test]
fn wifi_detail_rows_preserve_right_padding_and_scroll_gutter() {
    let make_net = |i: usize| tessera_desktop::system::WifiNetwork {
        ssid: if i == 0 {
            "OfficeWiFi".into()
        } else {
            format!("Network-{i}")
        },
        signal_bars: 4,
        security: tessera_desktop::system::WifiSecurity::WpaPsk,
        is_connected: i == 0,
        is_saved: i <= 1,
        auto_connect: i == 0,
        frequency_mhz: Some(5180),
    };

    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();

    // Unscrolled case: 2 networks fit easily, so the sheet auto-collapses
    // with no scrollbar and rows span the full inner card width.
    let mut panel = Dial::presented_for_test();
    panel.page = Page::Wifi;
    panel.status.wifi_enabled = Some(true);
    panel.status.wifi_ssid = Some("OfficeWiFi".into());
    panel.status.wifi_networks = vec![make_net(0), make_net(1)];
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);

    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    assert!(
        nodes
            .iter()
            .all(|n| n.role != optics_ui::A11yRole::ScrollArea),
        "fitting Wi-Fi list should not mount a scrollbar"
    );
    let row = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("OfficeWiFi"))
        .expect("Wi-Fi network row present")
        .bounds;
    let saved_row = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Network-1"))
        .expect("saved Wi-Fi network row present")
        .bounds;
    let more_btns: Vec<_> = nodes
        .iter()
        .filter(|n| n.name.as_deref() == Some("Network options"))
        .collect();
    assert_eq!(
        more_btns.len(),
        1,
        "only saved-but-disconnected rows render a disclosure button"
    );
    let more_btn = more_btns[0].bounds;
    assert!(
        (row.w - (panel.sheet.card.w - 2.0 * layout::CARD_PAD)).abs() < 0.5,
        "unscrolled Wi-Fi row spans full inner width: row_w={}, card_w={}",
        row.w,
        panel.sheet.card.w
    );
    assert!(
        more_btn.x + more_btn.w <= saved_row.x + saved_row.w - 14.0 + 0.5,
        "trailing Wi-Fi controls must stay inside the 14px right padding: btn_right={}, row_right={}",
        more_btn.x + more_btn.w,
        saved_row.x + saved_row.w
    );
    assert!(
        (panel.sheet.card.y + panel.sheet.card.h - (saved_row.y + saved_row.h) - layout::CARD_PAD)
            .abs()
            < 0.5,
        "Wi-Fi sheet collapses tightly to the last row + CARD_PAD"
    );

    // Overflowing case: 24 networks exceed the viewport, so the scroll area
    // mounts and rows leave SCROLL_GUTTER clear for the scrollbar.
    let mut overflowing = Dial::presented_for_test();
    overflowing.page = Page::Wifi;
    overflowing.status.wifi_enabled = Some(true);
    overflowing.status.wifi_ssid = Some("OfficeWiFi".into());
    overflowing.status.wifi_networks = (0..24).map(make_net).collect();
    render_headless(
        &mut ui,
        &mut overflowing,
        &input,
        &windows,
        &ws,
        &i18n,
        &mut out,
    );

    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    let scroll = nodes
        .iter()
        .find(|n| n.role == optics_ui::A11yRole::ScrollArea)
        .expect("overflowing Wi-Fi scroll area present")
        .bounds;
    let row = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("OfficeWiFi"))
        .expect("Wi-Fi network row present")
        .bounds;
    let saved_row = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Network-1"))
        .expect("saved Wi-Fi network row present")
        .bounds;
    let more_btn = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Network options"))
        .expect("Wi-Fi disclosure button present on saved row")
        .bounds;
    assert!(
        row.x + row.w <= scroll.x + scroll.w - SCROLL_GUTTER + 0.5,
        "Wi-Fi row must leave the scrollbar gutter clear: row_right={}, scroll_right={}",
        row.x + row.w,
        scroll.x + scroll.w
    );
    assert!(
        more_btn.x + more_btn.w <= saved_row.x + saved_row.w - 14.0 + 0.5,
        "trailing Wi-Fi controls must stay inside the 14px right padding: btn_right={}, row_right={}",
        more_btn.x + more_btn.w,
        saved_row.x + saved_row.w
    );
}

#[test]
fn wifi_connected_row_dismisses_passphrase_and_saved_row_keeps_disclosure_separate() {
    use tessera_desktop::system::{WifiLinkState, WifiNetwork, WifiSecurity};

    let mut panel = Dial::presented_for_test();
    panel.page = Page::Wifi;
    panel.status.wifi_enabled = Some(true);
    panel.status.wifi_state = WifiLinkState::Connected;
    panel.status.wifi_ssid = Some("Home-5G".into());
    panel.status.wifi_networks = vec![
        WifiNetwork {
            ssid: "Home-5G".into(),
            signal_bars: 4,
            security: WifiSecurity::WpaPsk,
            is_connected: true,
            is_saved: true,
            auto_connect: true,
            frequency_mhz: Some(5180),
        },
        WifiNetwork {
            ssid: "Office-5G".into(),
            signal_bars: 3,
            security: WifiSecurity::WpaPsk,
            is_connected: false,
            is_saved: true,
            auto_connect: false,
            frequency_mhz: Some(5745),
        },
        WifiNetwork {
            ssid: "Cafe-Locked".into(),
            signal_bars: 2,
            security: WifiSecurity::WpaPsk,
            is_connected: false,
            is_saved: false,
            auto_connect: false,
            frequency_mhz: Some(2437),
        },
    ];
    panel.open_wifi_passphrase("Cafe-Locked".into());
    panel.wifi_input_field.set_text("secret");

    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);

    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    let connected_row = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Home-5G"))
        .expect("connected row present")
        .bounds;

    // Clicking the connected row expands its action drawer and dismisses any
    // open passphrase prompt so it cannot keep capturing keyboard input.
    click(&mut panel, &mut ui, centre(connected_row), &mut out);
    assert_eq!(panel.wifi_expanded_ssid.as_deref(), Some("Home-5G"));
    assert_eq!(panel.wifi_input_ssid, None);
    assert!(panel.wifi_input_field.is_empty());
    assert!(out.system_actions.is_empty());

    // Re-render to pick up shifted bounds after the connected drawer opened,
    // then click the saved (disconnected) row's disclosure button.
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    let more_btn = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Network options"))
        .expect("saved row keeps its disclosure button")
        .bounds;
    click(&mut panel, &mut ui, centre(more_btn), &mut out);
    assert_eq!(panel.wifi_expanded_ssid.as_deref(), Some("Office-5G"));
    assert!(
        out.system_actions.is_empty(),
        "disclosure button opens options without connecting"
    );

    // Clicking the saved row body connects and closes the drawer.
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    let saved_row = snap
        .accessibility_nodes()
        .into_iter()
        .find(|n| n.name.as_deref() == Some("Office-5G"))
        .expect("saved row present")
        .bounds;
    click(
        &mut panel,
        &mut ui,
        (saved_row.x + 60.0, saved_row.y + saved_row.h * 0.5),
        &mut out,
    );
    assert_eq!(panel.wifi_expanded_ssid, None);
    assert_eq!(
        out.system_actions,
        vec![SystemAction::ConnectWifi {
            ssid: "Office-5G".into(),
            passphrase: None,
        }]
    );
}

#[test]
fn bluetooth_paired_row_keeps_disclosure_separate_from_connect() {
    use tessera_desktop::system::{BluetoothDevice, BluetoothKind, BluetoothLinkState};

    let mut panel = Dial::presented_for_test();
    panel.page = Page::Bluetooth;
    panel.status.bluetooth_enabled = Some(true);
    panel.status.bluetooth_state = BluetoothLinkState::Idle;
    panel.status.bluetooth_devices = vec![
        BluetoothDevice {
            address: "AA:BB:CC:DD:EE:01".into(),
            name: "Sony WH-1000XM5".into(),
            connected: true,
            paired: true,
            trusted: true,
            kind: BluetoothKind::Audio,
        },
        BluetoothDevice {
            address: "AA:BB:CC:DD:EE:02".into(),
            name: "MX Master 3S".into(),
            connected: false,
            paired: true,
            trusted: true,
            kind: BluetoothKind::Input,
        },
    ];

    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);

    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    let more_btns: Vec<_> = nodes
        .iter()
        .filter(|n| n.name.as_deref() == Some("Device options"))
        .collect();
    assert_eq!(
        more_btns.len(),
        1,
        "only paired-but-disconnected Bluetooth rows render a disclosure button"
    );
    let more_btn = more_btns[0].bounds;

    // Clicking the disclosure button opens options without connecting.
    click(&mut panel, &mut ui, centre(more_btn), &mut out);
    assert_eq!(
        panel.bluetooth_expanded_address.as_deref(),
        Some("AA:BB:CC:DD:EE:02")
    );
    assert!(out.system_actions.is_empty());

    // Clicking the paired row body connects and closes the drawer.
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    let paired_row = snap
        .accessibility_nodes()
        .into_iter()
        .find(|n| n.name.as_deref() == Some("MX Master 3S"))
        .expect("paired row present")
        .bounds;
    click(
        &mut panel,
        &mut ui,
        (paired_row.x + 60.0, paired_row.y + paired_row.h * 0.5),
        &mut out,
    );
    assert_eq!(panel.bluetooth_expanded_address, None);
    assert_eq!(
        out.system_actions,
        vec![SystemAction::ConnectBluetooth {
            address: "AA:BB:CC:DD:EE:02".into(),
        }]
    );
}

#[test]
fn detail_pages_auto_collapse_to_content_without_dead_space() {
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();

    // Bluetooth with 3 devices (one per section) must hug its last row tightly.
    let mut bt = Dial::presented_for_test();
    bt.page = Page::Bluetooth;
    bt.status.bluetooth_enabled = Some(true);
    bt.status.bluetooth_devices = vec![
        tessera_desktop::system::BluetoothDevice {
            address: "AA:BB:CC:00:00:01".into(),
            name: "Sony WH-1000XM5".into(),
            connected: true,
            paired: true,
            kind: tessera_desktop::system::BluetoothKind::Audio,
            trusted: false,
        },
        tessera_desktop::system::BluetoothDevice {
            address: "AA:BB:CC:00:00:02".into(),
            name: "Keychron K3".into(),
            connected: false,
            paired: true,
            kind: tessera_desktop::system::BluetoothKind::Input,
            trusted: false,
        },
        tessera_desktop::system::BluetoothDevice {
            address: "AA:BB:CC:00:00:03".into(),
            name: "Pixel Buds".into(),
            connected: false,
            paired: false,
            kind: tessera_desktop::system::BluetoothKind::Audio,
            trusted: false,
        },
    ];
    render_headless(&mut ui, &mut bt, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    assert!(
        nodes
            .iter()
            .all(|n| n.role != optics_ui::A11yRole::ScrollArea),
        "fitting Bluetooth list should not mount a scrollbar"
    );
    let last_row = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Pixel Buds"))
        .expect("last Bluetooth device rendered")
        .bounds;
    assert!(
        (bt.sheet.card.y + bt.sheet.card.h - (last_row.y + last_row.h) - layout::CARD_PAD).abs()
            < 0.5,
        "Bluetooth sheet must collapse tightly to last row: card_bottom={}, row_bottom={}",
        bt.sheet.card.y + bt.sheet.card.h,
        last_row.y + last_row.h
    );
    assert!(
        bt.sheet.card.h < 400.0,
        "Bluetooth sheet with 3 items must not keep a 520px cavern: {}",
        bt.sheet.card.h
    );

    // Profiles page with 3 power profiles collapses tightly to the last pill.
    let mut prof = Dial::presented_for_test();
    prof.page = Page::Profiles;
    prof.status.power_profile.name = "balanced".into();
    prof.status.power_profile.available = vec![
        "power-saver".into(),
        "balanced".into(),
        "performance".into(),
    ];
    render_headless(&mut ui, &mut prof, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    let last_pill = snap
        .accessibility_nodes()
        .into_iter()
        .find(|n| n.name.as_deref() == Some("performance"))
        .expect("last profile pill rendered")
        .bounds;
    assert!(
        (prof.sheet.card.y + prof.sheet.card.h - (last_pill.y + last_pill.h) - layout::CARD_PAD)
            .abs()
            < 0.5,
        "Profiles sheet must collapse tightly to last pill"
    );
    assert!(prof.sheet.card.h < 220.0);
}

#[test]
fn sheet_height_animates_smoothly_on_page_switch_and_retires_shrunk_footprint() {
    let mut panel = Dial::without_sources();
    panel.status.volume = Some(50);
    panel.status.brightness = Some(70);
    panel.status.bluetooth_enabled = Some(false);
    panel.open = true;
    panel.reveal.snap_to(1.0);

    // First resolve snaps to Main page height (no grow-from-zero on open).
    let main_h = panel.resolve_sheet(DISPLAY).card.h;
    assert!(panel.height_settled());

    // Switching to an empty Bluetooth page shrinks the target height and
    // transitions smoothly via the critically damped spring (no 1-frame snap,
    // no overshoot).
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Bluetooth, &mut out);
    let target_h = panel.target_height;
    assert!(
        target_h < main_h - 40.0,
        "expected shrink: main={main_h}, target={target_h}"
    );
    assert!(panel.anim_pending());

    panel.advance(0.016);
    let mid_h = panel.resolve_sheet(DISPLAY).card.h;
    assert!(
        mid_h < main_h && mid_h > target_h,
        "height must ease gradually instead of snapping: main={main_h}, mid={mid_h}, target={target_h}"
    );
    assert!(
        panel.retired_sheet.is_some(),
        "shrinking must retire the vacated pixels for swapchain repair"
    );

    let mut min_seen = mid_h;
    for _ in 0..120 {
        panel.advance(0.016);
        let h = panel.resolve_sheet(DISPLAY).card.h;
        min_seen = min_seen.min(h);
    }
    assert!(
        min_seen >= target_h - 0.5,
        "critically damped height spring must not overshoot: min_seen={min_seen}, target={target_h}"
    );
    assert!((panel.sheet.card.h - target_h).abs() < 0.5);
    assert!(panel.height_settled());
    assert!(!panel.anim_pending());

    // Reduced motion resolves height changes in a single frame.
    panel.set_reduced_motion(true);
    panel.show_page(Page::Main, &mut out);
    assert_eq!(panel.resolve_sheet(DISPLAY).card.h, main_h);
    assert!(panel.height_settled());
}

#[test]
fn closing_from_a_detail_page_holds_height_steady_while_exiting() {
    let mut panel = Dial::without_sources();
    panel.status.volume = Some(50);
    panel.status.brightness = Some(70);
    panel.status.bluetooth_enabled = Some(false);
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.page = Page::Bluetooth;

    let bt_h = panel.resolve_sheet(DISPLAY).card.h;
    let mut out = ChromeEvents::default();
    panel.close(&mut out);

    // While the reveal spring slides out, the card must not jump back up to
    // Main page height even though `close()` resets `self.page` to `Main`.
    panel.advance(0.016);
    assert!(panel.presented());
    let exiting_h = panel.resolve_sheet(DISPLAY).card.h;
    assert!(
        (exiting_h - bt_h).abs() < 0.5,
        "closing card height must stay steady: bt={bt_h}, exiting={exiting_h}"
    );
}

#[test]
fn expanding_inline_drawer_triggers_height_animation_immediately() {
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.page = Page::Bluetooth;
    panel.status.bluetooth_enabled = Some(true);
    panel.status.bluetooth_devices = vec![tessera_desktop::system::BluetoothDevice {
        address: "AA:BB:CC:00:00:01".into(),
        name: "Sony WH-1000XM5".into(),
        connected: true,
        paired: true,
        trusted: false,
        kind: tessera_desktop::system::BluetoothKind::Audio,
    }];

    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let collapsed_h = panel.sheet.card.h;
    assert!(!panel.anim_pending());

    let snap = ui.snapshot().unwrap();
    let nodes = snap.accessibility_nodes();
    assert!(
        nodes
            .iter()
            .all(|n| n.name.as_deref() != Some("Device options")),
        "connected Bluetooth row does not render a redundant disclosure button"
    );
    let row = nodes
        .into_iter()
        .find(|n| n.name.as_deref() == Some("Sony WH-1000XM5"))
        .expect("connected Bluetooth row present")
        .bounds;

    // Clicking the connected row opens the inline action drawer; the
    // component must immediately schedule the next frame to animate height.
    click(&mut panel, &mut ui, centre(row), &mut out);
    assert_eq!(
        panel.bluetooth_expanded_address.as_deref(),
        Some("AA:BB:CC:00:00:01")
    );
    assert!(
        panel.target_height > collapsed_h + 30.0,
        "drawer must increase target height: collapsed={collapsed_h}, target={}",
        panel.target_height
    );
    assert!(
        panel.anim_pending(),
        "opening an inline drawer must immediately schedule the height spring"
    );
}

#[test]
fn page_drill_in_and_out_animate_directionally_and_snap_with_reduced_motion() {
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.resolve_sheet(DISPLAY);
    assert!(panel.page_reveal_settled());

    let mut out = ChromeEvents::default();
    panel.show_page(Page::Bluetooth, &mut out);
    assert_eq!(panel.page_slide_dir, 1.0);
    assert_eq!(panel.page_reveal.value, 0.0);
    assert_eq!(panel.outgoing_page, Some(Page::Main));
    assert!(panel.anim_pending());

    panel.advance(0.016);
    assert!(panel.page_reveal.value > 0.0 && panel.page_reveal.value < 1.0);
    for _ in 0..120 {
        panel.advance(0.016);
    }
    assert!(panel.page_reveal_settled());
    assert_eq!(panel.outgoing_page, None);

    panel.show_page(Page::Main, &mut out);
    assert_eq!(panel.page_slide_dir, -1.0);
    assert_eq!(panel.page_reveal.value, 0.0);
    assert_eq!(panel.outgoing_page, Some(Page::Bluetooth));

    panel.set_reduced_motion(true);
    assert!(panel.page_reveal_settled());
    assert_eq!(panel.page_reveal.value, 1.0);
    assert_eq!(panel.outgoing_page, None);
}

#[test]
fn microphone_to_main_crossfade_freezes_outgoing_height_and_renders_microphone_layer() {
    let mut panel = Dial::presented_for_test();
    panel.set_reduced_motion(false);
    panel.status.microphone_volume = Some(75);
    panel.status.volume = Some(50);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let i18n = Localizer::default();
    let (windows, ws) = no_windows();
    let mut out = ChromeEvents::default();

    panel.show_page(Page::Microphone, &mut out);
    panel.page_reveal.snap_to(1.0);
    panel.outgoing_page = None;
    let input = Input::new(DISPLAY, 0.016);
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let mic_inner_h = (panel.sheet.card.h - layout::CARD_PAD * 2.0).max(1.0);

    // Returning to Main captures Microphone as the outgoing layer with its
    // frozen inner height so the fading-out page neither squashes nor flips to
    // the Sound page.
    panel.show_page(Page::Main, &mut out);
    assert_eq!(panel.outgoing_page, Some(Page::Microphone));
    assert!((panel.outgoing_height - mic_inner_h).abs() < 0.01);

    // Mid-transition frame renders both incoming Main and outgoing Microphone
    // cleanly under the card clip.
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    assert!(panel.page_reveal.value > 0.0 && panel.page_reveal.value < 1.0);
}

#[test]
fn detail_power_switch_snaps_on_entry_and_slides_smoothly_on_toggle() {
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.status.bluetooth_enabled = Some(true);

    // Entering Bluetooth while already powered on snaps directly to 1.0.
    let mut out = ChromeEvents::default();
    panel.show_page(Page::Bluetooth, &mut out);
    assert_eq!(panel.power_switch_progress(), 1.0);
    assert!(panel.power_switch_settled());

    // Turning Bluetooth off while on the page slides the thumb smoothly to 0.0.
    let mut next_status = panel.status.clone();
    next_status.bluetooth_enabled = Some(false);
    panel.update(ChromeUpdate::SystemStatus(&next_status));
    assert!(!panel.power_switch_settled());
    assert!(panel.anim_pending());

    panel.advance(0.016);
    let mid = panel.power_switch_progress();
    assert!(mid > 0.0 && mid < 1.0, "thumb must slide smoothly: {mid}");

    for _ in 0..120 {
        panel.advance(0.016);
    }
    assert_eq!(panel.power_switch_progress(), 0.0);
    assert!(panel.power_switch_settled());
}

#[test]
fn closing_session_strip_never_ticks_an_invisible_fade_spring() {
    let mut panel = Dial::without_sources();
    panel.open = true;
    panel.reveal.snap_to(1.0);
    panel.resolve_sheet(DISPLAY);

    panel.session_open = true;
    assert!(!panel.session_reveal_settled());
    for _ in 0..120 {
        panel.advance(0.016);
    }
    assert!(panel.session_reveal_settled());

    panel.session_open = false;
    assert!(
        panel.session_reveal_settled(),
        "dismissing the session strip must not keep an invisible spring alive"
    );
    panel.advance(0.016);
    assert_eq!(panel.session_reveal.value, 0.0);
}

#[test]
fn bluetooth_page_scans_once_only_when_powered() {
    for enabled in [None, Some(false), Some(true)] {
        let mut panel = Dial::presented_for_test();
        panel.status.bluetooth_enabled = enabled;
        let mut out = ChromeEvents::default();
        panel.show_page(Page::Bluetooth, &mut out);
        panel.show_page(Page::Bluetooth, &mut out);
        if enabled == Some(true) {
            assert!(matches!(
                out.system_actions.as_slice(),
                [SystemAction::ScanBluetooth]
            ));
        } else {
            assert!(out.system_actions.is_empty());
        }
    }
}

#[test]
fn bluetooth_detail_actions_validate() {
    let mut out = ChromeEvents::default();
    out.system_actions.push(SystemAction::ScanBluetooth);
    out.system_actions.push(SystemAction::PairBluetooth {
        address: "AC:12:34:56:78:9A".to_string(),
    });
    out.system_actions.push(SystemAction::ConnectBluetooth {
        address: "AC:12:34:56:78:9A".to_string(),
    });
    out.system_actions.push(SystemAction::DisconnectBluetooth {
        address: "AC:12:34:56:78:9A".to_string(),
    });
    out.system_actions.push(SystemAction::ForgetBluetooth {
        address: "AC:12:34:56:78:9A".to_string(),
    });
    assert_eq!(out.system_actions.len(), 5);
    assert!(
        out.system_actions
            .iter()
            .all(|action| action.validate().is_ok())
    );
}

#[test]
fn cast_detail_actions_validate() {
    let mut out = ChromeEvents::default();
    out.system_actions.push(SystemAction::ScanCast);
    out.system_actions.push(SystemAction::ConnectCast {
        sink: "/org/freedesktop/NetworkManager/WifiP2PPeer/1".to_string(),
    });
    out.system_actions
        .push(SystemAction::DisconnectCast { session: 7 });
    assert_eq!(out.system_actions.len(), 3);
    assert!(
        out.system_actions
            .iter()
            .all(|action| action.validate().is_ok())
    );
}

#[test]
fn bluetooth_tile_subtitle_prioritizes_the_connected_device() {
    let i18n = Localizer::default();

    // No radio service: unavailable, never a fabricated "Off".
    assert_eq!(
        Dial::bluetooth_tile_subtitle(&SystemStatus::default(), &i18n),
        i18n.text(Message::Unavailable)
    );

    // Radio off.
    let off = SystemStatus {
        bluetooth_enabled: Some(false),
        ..SystemStatus::default()
    };
    assert_eq!(
        Dial::bluetooth_tile_subtitle(&off, &i18n),
        i18n.text(Message::Off)
    );

    // Radio on with a live link names the device.
    let connected = SystemStatus {
        bluetooth_enabled: Some(true),
        bluetooth_state: tessera_desktop::system::BluetoothLinkState::Connected,
        bluetooth_devices: vec![tessera_desktop::system::BluetoothDevice {
            address: "AC:12:34:56:78:9A".to_string(),
            name: "Sony WH-1000XM5".to_string(),
            connected: true,
            paired: true,
            trusted: true,
            ..Default::default()
        }],
        ..SystemStatus::default()
    };
    assert_eq!(
        Dial::bluetooth_tile_subtitle(&connected, &i18n),
        "Sony WH-1000XM5"
    );
}

#[test]
fn test_inv_arch_80_cast_tile_reflects_status() {
    let i18n = Localizer::default();

    // An idle desktop reads as not casting, with no fabricated count.
    assert_eq!(
        Dial::cast_tile_subtitle(&SystemStatus::default(), &i18n),
        i18n.text(Message::NotCasting)
    );

    // A present extended display with no live stream names the display count.
    let extended = SystemStatus {
        virtual_displays: 2,
        ..SystemStatus::default()
    };
    assert_eq!(
        Dial::cast_tile_subtitle(&extended, &i18n),
        format!("{} · 2", i18n.text(Message::Displays))
    );

    // A live casting stream wins over a merely-present display.
    let casting = SystemStatus {
        virtual_displays: 2,
        cast_streams: 1,
        ..SystemStatus::default()
    };
    assert_eq!(
        Dial::cast_tile_subtitle(&casting, &i18n),
        format!("{} · 1", i18n.text(Message::Casting))
    );

    // A live service session names the sink even before a compositor counter
    // catches up; the subtitle never invents a session from network state.
    let session = SystemStatus {
        cast: tessera_desktop::system::CastStatus {
            sessions: vec![tessera_desktop::system::CastSession {
                id: 1,
                sink_id: "peer".to_owned(),
                sink_name: "Living Room TV".to_owned(),
                state: tessera_desktop::system::CastSessionState::Streaming,
                frames_sent: 30,
                audio: Some("AAC 00000001 00".to_owned()),
                failure: None,
            }],
            ..tessera_desktop::system::CastStatus::default()
        },
        ..SystemStatus::default()
    };
    assert_eq!(
        Dial::cast_tile_subtitle(&session, &i18n),
        format!("{} · Living Room TV", i18n.text(Message::Casting))
    );
}

#[test]
fn test_inv_arch_191_cast_tile_hidden_when_service_unavailable_and_idle() {
    assert!(!Dial::show_cast_tile(&SystemStatus::default()));

    let available = SystemStatus {
        cast: tessera_desktop::system::CastStatus {
            service: tessera_desktop::system::CastServiceState::Available,
            ..tessera_desktop::system::CastStatus::default()
        },
        ..SystemStatus::default()
    };
    assert!(Dial::show_cast_tile(&available));

    let virtual_only = SystemStatus {
        virtual_displays: 1,
        ..SystemStatus::default()
    };
    assert!(Dial::show_cast_tile(&virtual_only));

    let stream_only = SystemStatus {
        cast_streams: 1,
        ..SystemStatus::default()
    };
    assert!(Dial::show_cast_tile(&stream_only));
}

#[test]
fn keyboard_backlight_actions_validate() {
    let mut out = ChromeEvents::default();
    out.system_actions
        .push(SystemAction::SetKeyboardBrightness { level: 75 });
    out.system_actions
        .push(SystemAction::StepKeyboardBrightness);
    assert_eq!(out.system_actions.len(), 2);
    assert!(out.system_actions[0].validate().is_ok());
    assert!(out.system_actions[1].validate().is_ok());
}

#[test]

fn keyboard_backlight_policy_follows_hardware_granularity() {
    // Stepped hardware (e.g. a 3-rung backlight) yields a real ladder and maps
    // a reported level to its nearest rung.
    let stepped = SystemStatus {
        kbd_brightness: Some(50),
        kbd_brightness_levels: Some(3),
        ..SystemStatus::default()
    };
    assert_eq!(stepped.kbd_brightness_tiers(), Some(vec![0, 50, 100]));
    assert_eq!(stepped.kbd_brightness_tier_index(), 1);

    // Fine-grained hardware (max_brightness = 255) is not a stepped selector;
    // chrome falls back to a continuous fader.
    let fine = SystemStatus {
        kbd_brightness: Some(42),
        kbd_brightness_levels: Some(255),
        ..SystemStatus::default()
    };
    assert_eq!(fine.kbd_brightness_tiers(), None);

    // No backlight at all: nothing renders.
    let none = SystemStatus::default();
    assert_eq!(none.kbd_brightness_tiers(), None);
}

#[test]
fn keyboard_backlight_indicator_settles_on_the_active_tier() {
    let mut indicator = TieredIndicator::at(0);
    assert!(
        !indicator.anim_pending(0),
        "fresh indicator rests on tier 0"
    );
    // Travel to the top tier; reduced motion resolves in a single frame.
    indicator.advance(3, 1.0 / 60.0, true);
    assert!(
        !indicator.anim_pending(3),
        "reduced motion resolves in one frame"
    );
    assert!((indicator.spring.value - 3.0).abs() < 1e-3);
}

#[test]
fn indicator_spring_actually_overshoots() {
    // Regression: the indicator was tuned critically damped (ζ = 1.0), so the
    // "bounce" the comments and docs promised could not occur. The under-damped
    // tuning must cross its target before settling.
    let mut indicator = TieredIndicator::at(0);
    let mut overshot = false;
    for _ in 0..600 {
        indicator.advance(3, 1.0 / 120.0, false);
        if indicator.spring.value > 3.0 + 1e-3 {
            overshot = true;
        }
    }
    assert!(overshot, "an under-damped indicator must cross its target");
    assert!(!indicator.anim_pending(3), "and still settle on it");
}

#[test]
fn transport_targets_fit_inside_the_card_with_long_metadata() {
    let mut panel = Dial::presented_for_test();
    panel.now_playing = mpris::MediaHandle::mock().snapshot();
    panel.now_playing.title = "抖音精选电脑版".repeat(30);
    panel.now_playing.artist = "Artist ".repeat(50);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let card = resolved(&mut panel).card;
    let bottom = card.y + card.h - layout::CARD_PAD;
    let y = bottom - MEDIA_PAD - MEDIA_PLAY * 0.5;
    let mut out = ChromeEvents::default();
    for (dx, action) in [
        (-50.0, Message::MediaPrevious),
        (0.0, Message::MediaPause),
        (50.0, Message::MediaNext),
    ] {
        click(
            &mut panel,
            &mut ui,
            (card.x + card.w * 0.5 + dx, y),
            &mut out,
        );
        let (tip, rect) = panel.tip.expect("transport hit target");
        assert_eq!(tip, Tip::Media(action));
        assert!(rect.y >= bottom - MEDIA_H + MEDIA_PAD + MEDIA_ART + MEDIA_GAP);
        assert!(rect.y + rect.h <= bottom - MEDIA_PAD);
    }
    panel.now_playing.can_next = false;
    click(
        &mut panel,
        &mut ui,
        (card.x + card.w * 0.5 + 50.0, y),
        &mut out,
    );
    assert!(panel.tip.is_none());
}

#[test]
fn the_header_gauge_is_read_only_and_does_not_reserve_a_footer() {
    let mut panel = Dial::presented_for_test();
    let card = resolved(&mut panel).card;
    panel.status.battery = Some(tessera_desktop::system::BatteryStatus {
        percent: 100,
        charging: true,
        time: tessera_desktop::system::BatteryTime::Unknown,
    });
    assert_eq!(resolved(&mut panel).card.h, card.h);
    let settings = header_button(&panel, 0);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    click(
        &mut panel,
        &mut ui,
        (settings.x - 36.0, centre(settings).1),
        &mut out,
    );
    assert_eq!(panel.tip.map(|(tip, _)| tip), Some(Tip::Battery));
    assert!(panel.open && panel.surface == Sheet::Controls);
    assert!(out.system_actions.is_empty());
}

#[test]
fn mpris_mock_handle_state_and_commands() {
    let handle = mpris::MediaHandle::mock();
    let snap = handle.snapshot();
    assert!(snap.available);
    assert!(snap.playing);
    assert_eq!(snap.title, "Resonance");

    handle.send(mpris::MediaCommand::PlayPause);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let snap = handle.snapshot();
    assert!(!snap.playing);

    handle.send(mpris::MediaCommand::Next);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let snap = handle.snapshot();
    assert_eq!(snap.title, "Sunlight");
}

/// Dial is chrome like the Dock: its cards change with the
/// material and, under glass, report themselves for the frost beneath them
/// (ADR-0252, ADR-0253).
#[test]
fn the_sheet_is_drawn_in_the_shell_material() {
    use tessera_desktop::settings::{ColorScheme, Material};
    let (windows, workspaces) = no_windows();
    let i18n = Localizer::default();
    let input = Input::new(DISPLAY, 0.016);
    for material in Material::ALL {
        let mut panel = Dial::presented_for_test();
        let design = tessera_design::Design::for_appearance(ColorScheme::Dark, material);
        <Dial as Chrome>::update(&mut panel, ChromeUpdate::Appearance(&design));
        assert_eq!(
            panel.panel_colors().surface.components().3,
            design.colors.panel_surface.components().3,
            "{material:?}: the cards take the panel's material alpha"
        );
        let mut ui = optics_ui::Ui::headless().unwrap();
        let ((), bodies) = tessera_design::materials::record_backdrop_bodies(|| {
            render_headless(
                &mut ui,
                &mut panel,
                &input,
                &windows,
                &workspaces,
                &i18n,
                &mut ChromeEvents::default(),
            );
        });
        if material.samples_backdrop() {
            assert!(
                bodies.len() == 1,
                "{material:?}: only the visible sheet reports a body, got {}",
                bodies.len()
            );
        } else {
            assert!(bodies.is_empty(), "{material:?} takes no capture");
        }
    }
}

#[test]
fn the_input_region_covers_every_captured_point() {
    let mut panel = Dial::without_sources();
    let display = (1280.0, 800.0);
    tessera_shell_preview::testing::assert_input_region_covers_capture(&panel, display);
    let mut events = ChromeEvents::default();
    panel.toggle_dial(&mut events);
    assert!(panel.presented());
    tessera_shell_preview::testing::assert_input_region_covers_capture(&panel, display);
    assert!(
        !panel
            .input_region(
                display,
                &[],
                &WorkspaceSnapshot {
                    outputs: Vec::new()
                }
            )
            .is_empty()
    );
}

#[test]
fn notification_shortcut_opens_switches_and_closes_independently() {
    let mut panel = Dial::without_sources();
    let mut out = ChromeEvents::default();
    panel.toggle_echo(&mut out);
    assert!(panel.open && panel.surface == Sheet::Echo);
    panel.close_dial(&mut out);
    assert!(panel.is_echo_active() && panel.open);
    assert!(!panel.is_dial_active());
    assert!(panel.animation_deadline_in().is_none());
    panel.toggle(&mut out);
    assert!(panel.open && panel.surface == Sheet::Controls);
    panel.close_echo(&mut out);
    assert!(panel.is_dial_active() && panel.open);
    assert!(!panel.is_echo_active());
    assert!(panel.animation_deadline_in().is_none());
    panel.show_page(Page::Cast, &mut out);
    panel.open_echo(&mut out);
    assert_eq!(panel.page, Page::Main);
    assert!(!panel.scan_animating());
    assert_eq!(
        out.system_actions,
        [SystemAction::ScanCast, SystemAction::StopCastDiscovery]
    );
    panel.toggle_echo(&mut out);
    assert!(!panel.open);
}

#[test]
fn the_history_header_opens_controls_without_dismissing_messages() {
    let mut panel = Dial::presented_for_test();
    push_notifications(&panel, 2);
    let card = resolved(&mut panel).card;
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    panel.toggle_echo(&mut out);
    assert_eq!(panel.surface, Sheet::Echo);
    let controls = (card.x + 28.0, card.y + LIST_HEADER_H * 0.5);
    click(&mut panel, &mut ui, controls, &mut out);
    assert!(panel.open && panel.surface == Sheet::Controls);
    assert!(
        panel.anim_pending(),
        "the new sheet needs a frame after release"
    );
    assert!(out.dismissed_notifications.is_empty());
}

#[test]
fn notification_history_fits_complete_cards_on_a_small_display_and_shows_latest_first() {
    let mut panel = Dial::presented_for_test();
    push_notifications(&panel, 10);
    let mut out = ChromeEvents::default();
    panel.toggle_echo(&mut out);
    let card = panel.resolve_sheet((360.0, 320.0)).card;
    assert!(card.h <= 320.0 - 2.0 * tessera_shell::component::SCREEN_CORNER_INSET);
    assert!(card.h >= LIST_HEADER_H + 2.0 * notification::HEIGHT);
    assert_eq!(panel.echo.snapshot()[0].summary, "Summary 9");
    panel.key_char(&escape(), &mut out);
    assert!(!panel.open);
}

#[test]
fn profile_tile_opens_picker_without_changing_policy() {
    let mut panel = Dial::presented_for_test();
    panel.status.power_profile.name = "work".into();
    panel.status.power_profile.available = vec!["work".into(), "travel".into()];
    let card = resolved(&mut panel).card;
    // Without an active/available cast service, row 2 distributes Profiles,
    // Do Not Disturb, and Dark Mode evenly across the full row (ADR-0338).
    let profiles = (
        card.x + layout::CARD_PAD + 30.0,
        card.y + layout::CARD_PAD + HEADER_H + layout::SECTION_GAP + TILE_H * 1.5 + TILE_GAP,
    );
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    click(&mut panel, &mut ui, profiles, &mut out);
    assert_eq!(panel.page, Page::Profiles);
    assert!(out.system_actions.is_empty());
    assert_eq!(panel.status.power_profile.name, "work");
}

#[test]
fn tray_item_is_menu_accepts_a_primary_click_and_has_a_hover_label() {
    let mut panel = Dial::presented_for_test();
    panel.test_cells = tray_cells(1);
    panel.test_cells[0].item_is_menu = true;
    let card = resolved(&mut panel).card;
    let at = (
        card.x + card.w * 0.5,
        card.y + card.h - layout::CARD_PAD - TRAY_ROW_H * 0.5,
    );
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    click(&mut panel, &mut ui, at, &mut out);
    assert_eq!(panel.tray_tip, "Item 0");
    assert_eq!(panel.menu_open_for.as_deref(), Some("test.tray.0"));
    assert_eq!(panel.menu_path, [0]);
}

#[test]
fn bottom_history_reverses_navigation_and_switches_to_the_controls_anchor() {
    use tessera_desktop::{
        dock::DockPosition::*,
        hot_zone::{Corner, EdgeOffset, HotZoneBinding, HotZonePlace, HotZoneTarget},
        settings::SettingsSnapshot,
    };
    let mut panel = Dial::presented_for_test();
    let mut settings = SettingsSnapshot::default();
    settings.hot_zones.bindings = Some(vec![HotZoneBinding::new(
        HotZonePlace::corner(Corner::BottomLeft),
        HotZoneTarget::Notifications,
    )]);
    panel.update(ChromeUpdate::Settings(&settings));
    panel.present(Sheet::Echo, false, &mut ChromeEvents::default());
    push_notifications(&panel, 10);
    let sheet = panel.resolve_sheet(DISPLAY);
    assert_eq!(
        sheet.anchor,
        SheetAnchor {
            edge: Bottom,
            at: EdgeOffset::START,
        }
    );
    assert_eq!(sheet.card.x, 12.);
    assert_eq!(sheet.card.y + sheet.card.h, DISPLAY.1 - 12.);
    panel.key_char(
        &key(tessera_primitives::input::XKB_KEY_Up),
        &mut ChromeEvents::default(),
    );
    assert_eq!(panel.echo.scroll, 1.);
    panel.key_char(
        &key(tessera_primitives::input::XKB_KEY_Down),
        &mut ChromeEvents::default(),
    );
    assert_eq!(panel.echo.scroll, 0.);
    panel.present(Sheet::Controls, false, &mut ChromeEvents::default());
    assert_eq!(panel.resolve_sheet(DISPLAY).anchor, SheetAnchor::default());
}

#[test]
fn hot_zone_mount_positions_and_animates_dial_without_skew_and_retires_moves() {
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::{
        EdgeOffset, HotZoneBinding, HotZonePlace, HotZonePolicy, HotZoneTarget,
        edge_center_for_offset,
    };

    let mut panel = Dial::presented_for_test();
    let initial = panel.resolve_sheet(DISPLAY);
    assert_eq!(
        initial.anchor,
        SheetAnchor {
            edge: DockPosition::Top,
            at: EdgeOffset::DEFAULT_TOP_CONTROLS,
        }
    );
    let expected_center =
        edge_center_for_offset(DISPLAY.0, EdgeOffset::DEFAULT_TOP_CONTROLS).unwrap();
    assert!((initial.card.x + initial.card.w * 0.5 - expected_center).abs() < 0.5);
    assert_eq!(
        initial.card.y,
        tessera_shell::component::SCREEN_CORNER_INSET
    );

    let policy = HotZonePolicy {
        bindings: vec![HotZoneBinding::new(
            HotZonePlace::edge_center(DockPosition::Top),
            HotZoneTarget::Dial,
        )],
        ..HotZonePolicy::default()
    };
    panel.update(ChromeUpdate::HotZones(&policy));
    let centered = panel.resolve_sheet(DISPLAY);
    assert_eq!(
        centered.anchor,
        SheetAnchor {
            edge: DockPosition::Top,
            at: EdgeOffset::CENTER,
        }
    );
    assert_eq!(
        centered.card.y,
        tessera_shell::component::SCREEN_CORNER_INSET
    );
    assert_eq!(centered.card.x + centered.card.w * 0.5, DISPLAY.0 * 0.5);
    assert_eq!(centered.shifted(0.0).card.x, centered.card.x);
    assert!(centered.shifted(0.0).card.y < centered.card.y);

    // Old footprint is retained in damage regions until the retirement window drains.
    let regions = panel.damage_regions(&[], DISPLAY).unwrap();
    assert_eq!(regions.len(), 2);
    for _ in 0..RETIRE_FRAMES {
        panel.advance(0.016);
    }
    assert_eq!(panel.damage_regions(&[], DISPLAY).unwrap().len(), 1);
}

#[test]
fn uncapped_main_page_never_spawns_a_scrollbar_even_at_fractional_origins() {
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::EdgeOffset;

    let full_panel = |edge| {
        let mut panel = Dial::presented_for_test();
        panel.anchors.controls = SheetAnchor {
            edge,
            at: EdgeOffset::CENTER,
        };
        panel.reserved = bottom_dock_reserved();
        panel.status.volume = Some(53);
        panel.status.microphone_volume = Some(26);
        panel.status.brightness = Some(79);
        panel.status.kbd_brightness = Some(0);
        panel.status.kbd_brightness_levels = Some(3);
        panel.now_playing.available = true;
        panel.now_playing.title = "Now Playing".into();
        panel.now_playing.identity = "Chrome".into();
        panel.now_playing.playing = true;
        panel.now_playing.can_play_pause = true;
        panel.test_cells = tray_cells(1);
        panel
    };

    // Uncapped displays — including a fractional logical height that produces a
    // fractional card origin — must render without a scroll container or gutter.
    for (display, scale, edge) in [
        (DISPLAY, 2.0, DockPosition::Top),
        ((1462.857, 822.857), 1.75, DockPosition::Right),
    ] {
        let mut panel = full_panel(edge);
        let mut ui = optics_ui::Ui::headless().unwrap();
        ui.set_scale(scale);
        let mut out = ChromeEvents::default();
        let i18n = Localizer::default();
        let input = Input::new(display, 0.016);
        let (windows, ws) = no_windows();
        render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
        let snap = ui.snapshot().unwrap();
        let nodes = snap.accessibility_nodes();
        assert!(
            nodes
                .iter()
                .all(|n| n.role != optics_ui::A11yRole::ScrollArea),
            "uncapped main page on {display:?} must not mount a scroll viewport"
        );
        let bt = nodes
            .iter()
            .find(|n| {
                n.name.as_deref() == Some("Bluetooth") && n.role == optics_ui::A11yRole::Button
            })
            .expect("Bluetooth tile present");
        let expected_half = ((panel.sheet.card.w - layout::CARD_PAD * 2.0) - TILE_GAP) * 0.5;
        assert!(
            (bt.bounds.w - expected_half).abs() < 0.5,
            "uncapped tiles keep full width without a scrollbar gutter: got {}, expected {expected_half}",
            bt.bounds.w
        );
    }

    // A genuinely short output still mounts the scroll viewport so no control
    // is clipped out of reach.
    let mut panel = full_panel(DockPosition::Top);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let input = Input::new((1280.0, 500.0), 0.016);
    let (windows, ws) = no_windows();
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap = ui.snapshot().unwrap();
    assert!(
        snap.accessibility_nodes()
            .iter()
            .any(|n| n.role == optics_ui::A11yRole::ScrollArea),
        "capped main page must mount a scroll viewport"
    );
}

#[test]
fn audio_detail_page_scrolls_when_outputs_exceed_viewport() {
    let mut panel = Dial::presented_for_test();
    panel.page = Page::Sound;
    panel.status.audio_outputs = (0..24)
        .map(|i| tessera_desktop::system::AudioOutput {
            name: format!("alsa_output.dev_{i}"),
            description: format!("Output Device {i}"),
            kind: tessera_desktop::system::AudioOutputKind::Speaker,
            is_default: i == 0,
        })
        .collect();

    let mut ui = optics_ui::Ui::headless().unwrap();
    let mut out = ChromeEvents::default();
    let i18n = Localizer::default();
    let mut input = Input::new(DISPLAY, 0.016);
    let (windows, ws) = no_windows();
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap1 = ui.snapshot().unwrap();
    let nodes1 = snap1.accessibility_nodes();
    let scroll = nodes1
        .iter()
        .find(|n| n.role == optics_ui::A11yRole::ScrollArea)
        .expect("audio detail scroll area present")
        .bounds;
    // Scroll viewport stays inside the card's bottom padding.
    assert!(
        scroll.y + scroll.h <= panel.sheet.card.y + panel.sheet.card.h - layout::CARD_PAD + 0.5
    );
    let first_y1 = nodes1
        .iter()
        .find(|n| n.name.as_deref() == Some("Output Device 0"))
        .expect("first output rendered")
        .bounds
        .y;

    input.set_cursor(scroll.x + 20.0, scroll.y + 20.0);
    input.set_scroll(0.0, -5.0);
    render_headless(&mut ui, &mut panel, &input, &windows, &ws, &i18n, &mut out);
    let snap2 = ui.snapshot().unwrap();
    let first_y2 = snap2
        .accessibility_nodes()
        .into_iter()
        .find(|n| n.name.as_deref() == Some("Output Device 0"))
        .expect("first output still rendered")
        .bounds
        .y;
    assert!(
        first_y2 < first_y1,
        "overflowing audio detail list must scroll: before={first_y1}, after={first_y2}"
    );
}

#[test]
fn inline_actions_change_ink_keep_focus_and_restore_the_parent_theme() {
    use optics_ui::{MouseButton, Ui, key};
    // Guard the plateless inline-action aesthetic: hover and press must never
    // reintroduce a circular/pill background wash behind inline icon buttons.
    let expected_inline = optics_ui::Style::new()
        .with_bg_hover(Color::TRANSPARENT)
        .with_bg_pressed(Color::TRANSPARENT);
    assert_eq!(
        format!("{:?}", inline_style()),
        format!("{expected_inline:?}")
    );
    for hud in [DialColors::dark(), DialColors::light()] {
        let mut ui = Ui::headless().unwrap();
        ui.set_reduced_motion(true);
        let mut draw = |input: &Input| {
            let result = ui.frame(input, |f| {
                let base = themes::hud(&hud);
                f.set_theme(base);
                f.push_style(themes::dial_feedback(&hud));
                let mut ink = Color::TRANSPARENT;
                let response = inline_action(
                    f,
                    "test-expand",
                    "Expand",
                    LayoutOpts {
                        width: 32.0,
                        height: 32.0,
                        ..Default::default()
                    },
                    hud.text_muted,
                    hud.text,
                    |f| {
                        ink = f.theme().fg();
                        f.icon(optics_ui::Icon::ChevronRight, 16.0);
                    },
                );
                assert_eq!(f.theme().fg(), base.fg());
                f.pop_style();
                (response, ink)
            });
            let snap = ui.snapshot().unwrap();
            ui.activate(&snap).unwrap();
            result
        };
        let mut input = Input::new((120.0, 120.0), 0.016);
        input.set_cursor(90.0, 90.0);
        draw(&input);
        let (rest, ink) = draw(&input);
        assert_eq!(ink, hud.text_muted);
        input.set_cursor(rest.rect.x + 2.0, rest.rect.y + 2.0);
        let (hover, ink) = draw(&input);
        assert!(hover.hovered);
        assert_eq!(ink, hud.text);
        input.set_mouse_down(MouseButton::Left, true);
        input.set_mouse_pressed(MouseButton::Left, true);
        let (_, pressed) = draw(&input);
        assert!(pressed.a() < ink.a());
        input.set_mouse_down(MouseButton::Left, false);
        input.set_mouse_pressed(MouseButton::Left, false);
        input.set_mouse_released(MouseButton::Left, true);
        assert!(draw(&input).0.clicked);
        let mut keyboard = Input::new((120.0, 120.0), 0.016);
        keyboard.set_cursor(90.0, 90.0);
        draw(&keyboard);
        keyboard.push_key(key::TAB, true, false);
        // Optics resolves traversal at the end of the input frame.
        draw(&keyboard);
        keyboard = Input::new((120.0, 120.0), 0.016);
        keyboard.set_cursor(90.0, 90.0);
        let (focus, ink) = draw(&keyboard);
        assert!(focus.focus_visible);
        assert_eq!(ink, hud.text);
    }
}

#[test]
fn quick_toggle_tiles_keep_still_surface_on_hover_and_preserve_press_and_focus() {
    use optics_ui::{MouseButton, Ui, key};
    // Guard the still-surface tile aesthetic: quick-toggle tiles suppress
    // `bg_hover` so their tonal block never flashes on hover, while leaving
    // `bg_pressed` unset so inherited press feedback stays intact.
    let expected_tile = optics_ui::Style::new().with_bg_hover(Color::TRANSPARENT);
    assert_eq!(
        format!("{:?}", tile_still_style()),
        format!("{expected_tile:?}")
    );
    for hud in [DialColors::dark(), DialColors::light()] {
        for active in [false, true] {
            let mut ui = Ui::headless().unwrap();
            ui.set_reduced_motion(true);
            let mut draw = |input: &Input| {
                let result = ui.frame(input, |f| {
                    let base = themes::hud(&hud);
                    f.set_theme(base);
                    f.push_style(themes::dial_feedback(&hud));
                    let response = render_compact_quick_toggle_tile(
                        f,
                        "test-dnd",
                        "Do Not Disturb",
                        tessera_design::icons::Glyph::Moon.id(),
                        active,
                        (112.0, TILE_H),
                        hud,
                    );
                    assert_eq!(f.theme().fg(), base.fg());
                    f.pop_style();
                    response
                });
                let snap = ui.snapshot().unwrap();
                ui.activate(&snap).unwrap();
                result
            };
            let mut input = Input::new((200.0, 120.0), 0.016);
            input.set_cursor(180.0, 100.0);
            draw(&input);
            let rest = draw(&input);
            assert!(!rest.hovered);
            input.set_cursor(rest.rect.x + 12.0, rest.rect.y + 12.0);
            let hover = draw(&input);
            assert!(hover.hovered);
            input.set_mouse_down(MouseButton::Left, true);
            input.set_mouse_pressed(MouseButton::Left, true);
            draw(&input);
            input.set_mouse_down(MouseButton::Left, false);
            input.set_mouse_pressed(MouseButton::Left, false);
            input.set_mouse_released(MouseButton::Left, true);
            assert!(draw(&input).clicked);
            let mut keyboard = Input::new((200.0, 120.0), 0.016);
            keyboard.set_cursor(180.0, 100.0);
            draw(&keyboard);
            keyboard.push_key(key::TAB, true, false);
            draw(&keyboard);
            keyboard = Input::new((200.0, 120.0), 0.016);
            keyboard.set_cursor(180.0, 100.0);
            assert!(draw(&keyboard).focus_visible);
        }
    }
}

#[test]
fn dial_converges_to_zero_composition_and_idle() {
    let display = (1920.0, 1080.0);
    let center = (960.0, 540.0);
    let dt = 1.0 / 60.0;
    let mut shell = tessera_shell::Shell::headless().unwrap();
    shell.add(Box::new(Dial::without_sources()));
    shell.with_component_events::<Dial, _>(Dial::open_dial);
    for _ in 0..10 {
        shell.prepare_frame(&tessera_shell_preview::testing::input_at(
            display, dt, center,
        ));
        tessera_shell_preview::testing::present(&mut shell);
    }
    assert!(shell.requires_composition(), "Dial should be visible");
    shell.with_component_events::<Dial, _>(Dial::close_dial);
    tessera_shell_preview::testing::assert_converges_to_idle(
        "Dial", &mut shell, display, center, dt, 180,
    );
}
