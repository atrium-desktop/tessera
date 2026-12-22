use optics_ui::{A11yNode, A11yRole, a11y_flags};
use tessera_desktop::settings::DockSettings;

use super::*;

/// Build one frame, present it, and return its accessibility tree.
fn present(
    ui: &mut optics_ui::Ui,
    host: &mut SettingsHost,
    input: &optics_ui::Input,
    size: (f32, f32),
    i18n: &Localizer,
) -> Vec<A11yNode> {
    ui.frame(input, |f| host.render(f, size, i18n));
    let snapshot = ui.snapshot().unwrap();
    ui.activate(&snapshot).unwrap();
    snapshot.accessibility_nodes()
}

fn snapshot(revision: u64) -> SettingsSnapshot {
    SettingsSnapshot {
        revision,
        ..SettingsSnapshot::default()
    }
}

fn connected() -> SettingsHost {
    let mut host = SettingsHost::new(None);
    host.apply_snapshot(snapshot(1));
    host
}

fn click(at: (f32, f32), size: (f32, f32), phase: u8) -> optics_ui::Input {
    let mut input = optics_ui::Input::new(size, 0.016);
    input.set_cursor(at.0, at.1);
    match phase {
        1 => {
            input.set_mouse_down(optics_ui::MouseButton::Left, true);
            input.set_mouse_pressed(optics_ui::MouseButton::Left, true);
        }
        2 => {
            input.set_mouse_released(optics_ui::MouseButton::Left, true);
        }
        _ => {}
    }
    input
}

/// Hover, press, and release at `at`, returning the tree after release.
fn click_at(
    ui: &mut optics_ui::Ui,
    host: &mut SettingsHost,
    at: (f32, f32),
    size: (f32, f32),
    i18n: &Localizer,
) -> Vec<A11yNode> {
    for phase in 0..3 {
        present(ui, host, &click(at, size, phase), size, i18n);
    }
    present(ui, host, &optics_ui::Input::new(size, 0.016), size, i18n)
}

fn center(node: &A11yNode) -> (f32, f32) {
    (
        node.bounds.x + node.bounds.w * 0.5,
        node.bounds.y + node.bounds.h * 0.5,
    )
}

#[test]
fn hot_zones_can_clear_the_shared_action_and_apply_once() {
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::{EdgeOffset, HotZonePlace};
    let size = (1080., 820.);
    let i18n = Localizer::new("en-US");
    let mut host = connected();
    assert!(host.navigate("hot-zones"));
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let action = nodes
        .iter()
        .find(|n| {
            n.role == A11yRole::Disclosure
                && n.name.as_deref() == Some(i18n.text(Message::Notifications))
        })
        .expect("right click opens Notifications");
    let menu = click_at(&mut ui, &mut host, center(action), size, &i18n);
    let empty = menu
        .iter()
        .find(|n| {
            n.role == A11yRole::MenuItem && n.name.as_deref() == Some(i18n.text(Message::ZoneEmpty))
        })
        .expect("choose Unassigned");
    click_at(&mut ui, &mut host, center(empty), size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    assert!(!host.has_outbox());
    let apply = nodes
        .iter()
        .find(|n| {
            n.role == A11yRole::Button
                && n.name.as_deref() == Some(i18n.text(Message::SettingsApply))
        })
        .expect("an explicit edit");
    click_at(&mut ui, &mut host, center(apply), size, &i18n);
    let out = host.take_outbox();
    let [
        (
            Some(1),
            SettingsAction::SetHotZones {
                bindings: Some(bindings),
            },
        ),
    ] = out.as_slice()
    else {
        panic!("unexpected edit {out:?}")
    };
    let shared = bindings
        .iter()
        .find(|b| {
            b.place == HotZonePlace::edge(DockPosition::Top, EdgeOffset::DEFAULT_TOP_CONTROLS)
        })
        .unwrap();
    assert_eq!(shared.secondary, None);
    assert_eq!(bindings.len(), 5);
}

#[test]
fn every_control_has_an_accessible_name_on_every_page() {
    let i18n = Localizer::new("en-US");
    for size in [(1080.0, 760.0), (560.0, 720.0)] {
        let mut host = connected();
        let pages: Vec<_> = host.visible_modules(&i18n).iter().map(|m| m.id).collect();
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        for page in pages {
            host.navigate(page.as_str());
            present(&mut ui, &mut host, &idle, size, &i18n);
            for node in present(&mut ui, &mut host, &idle, size, &i18n) {
                let interactive = [
                    A11yRole::Button,
                    A11yRole::Checkbox,
                    A11yRole::Slider,
                    A11yRole::TextField,
                    A11yRole::Disclosure,
                ]
                .contains(&node.role);
                if interactive {
                    assert!(
                        node.name
                            .as_deref()
                            .is_some_and(|name| !name.trim().is_empty() && !name.starts_with("##")),
                        "{} at {size:?}: unnamed {node:?}",
                        page.as_str()
                    );
                }
            }
        }
    }
}

#[test]
fn controls_carry_their_row_title_and_subtitle() {
    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let mut host = connected();
    host.navigate("appearance");
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let motion = nodes
        .iter()
        .find(|node| node.role == A11yRole::Checkbox)
        .expect("the reduced-motion switch");
    assert_eq!(
        motion.name.as_deref(),
        Some(i18n.text(Message::ReducedMotion))
    );
    assert_eq!(
        motion.description.as_deref(),
        Some(i18n.text(Message::ReducedMotionDescription))
    );
    assert!(nodes.iter().any(|node| {
        node.role == A11yRole::TextField
            && node.name.as_deref() == Some(i18n.text(Message::AccentColor))
    }));
    // A slider reads out the same formatted value the row shows.
    let full = present(
        &mut ui,
        &mut host,
        &{
            let mut input = optics_ui::Input::new(size, 0.016);
            input.set_scroll_pixels(0.0, -4000.0);
            input.set_cursor(700.0, 400.0);
            input
        },
        size,
        &i18n,
    );
    let text_scale = full
        .iter()
        .chain(nodes.iter())
        .find(|node| {
            node.role == A11yRole::Slider
                && node.name.as_deref() == Some(i18n.text(Message::TextScale))
        })
        .expect("the text-scale slider");
    assert_eq!(text_scale.value.as_deref(), Some("100%"));
}

#[test]
fn about_replays_offline_and_the_compact_menu_stays_interactive() {
    let i18n = Localizer::new("zh-CN");
    let size = (540., 720.);
    let mut host = SettingsHost::new(Some("about"));
    let idle = optics_ui::Input::new(size, 0.016);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let replay = nodes
        .iter()
        .find(|node| node.name.as_deref() == Some(i18n.text(Message::ReplayDevice)))
        .expect("replay control");
    for phase in 0..3 {
        present(
            &mut ui,
            &mut host,
            &click(center(replay), size, phase),
            size,
            &i18n,
        );
    }
    assert!(host.illustration.unwrap().replay);
    assert!(!host.has_outbox());
    let trigger = nodes
        .iter()
        .find(|node| node.role == A11yRole::Disclosure)
        .unwrap();
    let open = click_at(&mut ui, &mut host, center(trigger), size, &i18n);
    assert!(host.overlay_open);
    assert!(open.iter().any(|node| node.role == A11yRole::Menu));
    assert!(!host.illustration.unwrap().replay);
}

#[test]
fn a_menu_opens_below_its_trigger_and_works_from_the_keyboard() {
    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let mut host = connected();
    host.navigate("appearance");
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let trigger = nodes
        .iter()
        .find(|node| node.role == A11yRole::Disclosure)
        .expect("the material menu")
        .clone();

    let nodes = click_at(&mut ui, &mut host, center(&trigger), size, &i18n);
    let menu = nodes
        .iter()
        .find(|node| node.role == A11yRole::Menu)
        .expect("the menu opens on click");
    let trigger_bottom = trigger.bounds.y + trigger.bounds.h;
    assert!(
        menu.bounds.y >= trigger_bottom - 1.0,
        "the menu covers its trigger: {menu:?} over {trigger:?}"
    );
    assert!(menu.bounds.x >= 0.0 && menu.bounds.x + menu.bounds.w <= size.0);
    let items: Vec<_> = nodes
        .iter()
        .filter(|node| node.role == A11yRole::MenuItem)
        .collect();
    assert_eq!(items.len(), 4, "one item per material");
    assert_eq!(
        items
            .iter()
            .filter(|item| item.flags & a11y_flags::SELECTED != 0)
            .count(),
        1,
        "exactly the current material is marked selected"
    );

    // Down, then Return, picks the next material from the keyboard.
    let mut down = optics_ui::Input::new(size, 0.016);
    down.push_key(optics_ui::key::DOWN, true, false);
    present(&mut ui, &mut host, &down, size, &i18n);
    let mut enter = optics_ui::Input::new(size, 0.016);
    enter.push_key(optics_ui::key::RETURN, true, false);
    present(&mut ui, &mut host, &enter, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    assert!(
        !nodes.iter().any(|node| node.role == A11yRole::Menu),
        "choosing closes the menu"
    );
    assert_eq!(
        host.modules.draft_state(host.selected()),
        DraftState::Dirty,
        "the keyboard choice reached the draft"
    );
}

#[test]
fn the_display_picker_locks_while_a_display_has_pending_edits() {
    use crate::modules::display::tests::output;
    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let mut host = SettingsHost::new(Some("display"));
    let mut first = snapshot(1);
    first.display = tessera_desktop::settings::DisplayStatus {
        configurable: true,
        topology: tessera_desktop::output::DisplayTopology::Auto,
        outputs: vec![
            output("eDP-1", 0, 0, 1920, 1080),
            output("DP-1", 1920, 0, 2560, 1440),
        ],
        vrr_modes: Default::default(),
        error: None,
        pending_revert_seconds: None,
    };
    host.apply_snapshot(first);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let tiles = |nodes: &[A11yNode]| {
        nodes
            .iter()
            .filter(|node| {
                node.role == A11yRole::Button
                    && matches!(node.name.as_deref(), Some("eDP-1" | "DP-1"))
            })
            .count()
    };
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    assert_eq!(tiles(&nodes), 2, "a clean editor can switch displays");

    // Edit the shown display: click near the high end of its scale slider.
    let scale = nodes
        .iter()
        .find(|node| node.role == A11yRole::Slider)
        .expect("the scale slider")
        .clone();
    let right = (
        scale.bounds.x + scale.bounds.w - 2.0,
        scale.bounds.y + scale.bounds.h * 0.5,
    );
    click_at(&mut ui, &mut host, right, size, &i18n);
    assert_eq!(host.modules.draft_state(host.selected()), DraftState::Dirty);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    assert_eq!(
        tiles(&nodes),
        1,
        "only the display being edited stays interactive until apply or revert"
    );
}

#[test]
fn escape_closes_an_open_menu_before_clearing_the_search() {
    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let mut host = connected();
    host.navigate("appearance");
    host.set_search("a");
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let trigger = nodes
        .iter()
        .find(|node| node.role == A11yRole::Disclosure)
        .unwrap()
        .clone();
    click_at(&mut ui, &mut host, center(&trigger), size, &i18n);
    present(&mut ui, &mut host, &idle, size, &i18n);
    assert!(!host.escape(), "the open menu takes Escape");
    assert_eq!(host.search_query(), "a");
    let mut escape = optics_ui::Input::new(size, 0.016);
    escape.push_key(optics_ui::key::ESCAPE, true, false);
    present(&mut ui, &mut host, &escape, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    assert!(!nodes.iter().any(|node| node.role == A11yRole::Menu));
    assert!(host.escape(), "with no menu open, Escape clears the search");
    assert_eq!(host.search_query(), "");
}

#[test]
fn controls_grow_with_the_text_scale() {
    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let height_at = |scale: f64| {
        let mut host = SettingsHost::new(Some("appearance"));
        let mut first = snapshot(1);
        first.preferences.text_scale = scale;
        host.apply_snapshot(first);
        let mut ui = optics_ui::Ui::headless().unwrap();
        ui.set_text_scale(host.text_scale());
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        present(&mut ui, &mut host, &idle, size, &i18n)
            .into_iter()
            .find(|node| node.role == A11yRole::Disclosure)
            .map(|node| node.bounds.h)
            .unwrap()
    };
    let normal = height_at(1.0);
    let large = height_at(2.0);
    assert!(
        large >= normal * 1.9,
        "a menu trigger must grow with its text: {normal} -> {large}"
    );
}

#[test]
fn either_contrast_preference_strengthens_the_window() {
    let mut host = connected();
    assert!(!host.high_contrast());
    let mut high = snapshot(2);
    high.preferences.accessibility.visual.high_contrast = true;
    host.apply_snapshot(high);
    assert!(host.high_contrast());
    let mut high = snapshot(3);
    high.preferences.contrast = tessera_desktop::settings::Contrast::High;
    host.apply_snapshot(high);
    assert!(host.high_contrast());
    assert!(host.palette().high_contrast);
}

#[test]
fn opens_on_the_deep_linked_module() {
    assert_eq!(
        SettingsHost::new(Some("power")).selected(),
        ModuleId::new("power")
    );
}

#[test]
fn an_unknown_deep_link_falls_back_to_the_first_available_module() {
    assert_eq!(
        SettingsHost::new(Some("nope")).selected(),
        ModuleId::new("display")
    );
}

#[test]
fn navigation_reports_whether_the_target_resolved() {
    let mut host = connected();
    assert!(host.navigate("Dock"));
    assert_eq!(host.selected(), ModuleId::new("dock"));
    assert!(!host.navigate("missing"));
    assert_eq!(host.selected(), ModuleId::new("dock"));
}

#[test]
fn older_snapshots_never_roll_the_page_back() {
    let mut host = connected();
    host.apply_snapshot(snapshot(5));
    host.apply_snapshot(snapshot(3));
    assert_eq!(host.snapshot().map(|s| s.revision), Some(5));
}

#[test]
fn the_outbox_keeps_the_newest_draft_of_each_kind() {
    let mut host = connected();
    let idle = |dim| SettingsAction::SetIdle {
        settings: {
            let mut p = tessera_desktop::power::PowerProfiles::default();
            p.profiles[0].battery.dim_after_seconds = dim;
            p
        },
    };
    host.queue(idle(10));
    host.queue(SettingsAction::SetDock {
        settings: DockSettings::default(),
    });
    host.queue(idle(20));
    let out = host.take_outbox();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0, Some(1));
    assert!(matches!(out[0].1, SettingsAction::SetDock { .. }));
    assert_eq!(out[1], (Some(2), idle(20)));
    assert!(host.take_outbox().is_empty());
}

#[test]
fn nothing_leaves_while_the_link_is_down_and_drafts_survive() {
    let mut host = connected();
    host.connection_lost("socket closed".into());
    host.queue(SettingsAction::SetDock {
        settings: DockSettings::default(),
    });
    assert!(host.take_outbox().is_empty());
    assert!(host.has_outbox());
    host.apply_snapshot(snapshot(2));
    assert_eq!(host.take_outbox().len(), 1);
}

#[test]
fn a_read_only_link_survives_snapshots_and_still_drains_drafts() {
    let mut host = SettingsHost::new(None);
    host.linked(Some("scope refused".into()));
    host.apply_snapshot(snapshot(1));
    assert_eq!(
        host.connection(),
        &Connection::ReadOnly {
            reason: "scope refused".into()
        }
    );
    host.queue(SettingsAction::SetDock {
        settings: DockSettings::default(),
    });
    assert_eq!(host.take_outbox().len(), 1, "the link refuses it visibly");
    host.linked(None);
    assert_eq!(host.connection(), &Connection::Connected);
}

#[test]
fn focus_search_targets_the_scoped_text_field() {
    let i18n = Localizer::new("en-US");
    let mut host = connected();
    let mut ui = optics_ui::Ui::headless().unwrap();
    let size = (960.0, 680.0);
    let idle = optics_ui::Input::new(size, 0.016);
    host.focus_search();
    ui.frame(&idle, |f| host.render(f, size, &i18n));
    let mut typed = optics_ui::Input::new(size, 0.016);
    typed.set_text("dock");
    ui.frame(&typed, |f| host.render(f, size, &i18n));
    assert_eq!(host.search_query(), "dock");
}

#[test]
fn every_page_builds_with_unique_ids_in_both_schemes_and_widths() {
    let i18n = Localizer::new("en-US");
    for scheme in [
        tessera_desktop::settings::ColorScheme::Dark,
        tessera_desktop::settings::ColorScheme::Light,
    ] {
        // Wide (labelled rail) and compact (icon rail).
        for size in [(1080.0, 760.0), (560.0, 720.0)] {
            let mut host = SettingsHost::new(None);
            let mut first = snapshot(1);
            first.preferences.color_scheme = scheme;
            host.apply_snapshot(first);
            let pages: Vec<_> = host
                .visible_modules(&i18n)
                .iter()
                .map(|module| module.id)
                .collect();
            let mut ui = optics_ui::Ui::headless().unwrap();
            for page in pages {
                assert!(host.navigate(page.as_str()));
                for _ in 0..2 {
                    let input = optics_ui::Input::new(size, 0.016);
                    ui.frame(&input, |f| host.render(f, size, &i18n));
                }
                assert!(
                    ui.stats().duplicate_count == 0,
                    "{} at {size:?} in {scheme:?} built duplicate widget ids",
                    page.as_str()
                );
            }
        }
    }
}

/// An explicit module whose draft the test drives directly.
struct FakeExplicit {
    state: std::rc::Rc<std::cell::Cell<DraftState>>,
    applied: std::rc::Rc<std::cell::Cell<u32>>,
    reverted: std::rc::Rc<std::cell::Cell<u32>>,
}

impl crate::module::SettingsModule for FakeExplicit {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("fake"),
            title: Message::Display,
            summary: Message::DisplayDescription,
            icon: Glyph::Monitor.id(),
            tint: kit::PageTint::Blue,
            category: ModuleCategory::System,
            keywords: &[],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, _frame: &mut Frame, _kit: &Kit, _out: &mut ModuleEvents) {}

    fn update_settings(&mut self, _snapshot: &SettingsSnapshot) {}

    fn draft_state(&self) -> DraftState {
        self.state.get()
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        self.applied.set(self.applied.get() + 1);
        out.actions.push(SettingsAction::SetDock {
            settings: DockSettings::default(),
        });
        self.state.set(DraftState::Clean);
    }

    fn revert(&mut self) {
        self.reverted.set(self.reverted.get() + 1);
        self.state.set(DraftState::Clean);
    }
}

#[test]
fn the_apply_bar_applies_and_reverts_the_selected_draft() {
    use std::cell::Cell;
    use std::rc::Rc;
    let state = Rc::new(Cell::new(DraftState::Dirty));
    let applied = Rc::new(Cell::new(0));
    let reverted = Rc::new(Cell::new(0));
    let mut modules = ModuleRegistry::default();
    modules.register(FakeExplicit {
        state: state.clone(),
        applied: applied.clone(),
        reverted: reverted.clone(),
    });
    let mut host = SettingsHost::with_modules(modules, Some("fake"));
    host.apply_snapshot(snapshot(4));

    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let button = |nodes: &[A11yNode], label: Message| {
        nodes
            .iter()
            .find(|node| {
                node.role == A11yRole::Button && node.name.as_deref() == Some(i18n.text(label))
            })
            .cloned()
    };
    let apply = button(&nodes, Message::SettingsApply).expect("a dirty draft shows the bar");
    click_at(&mut ui, &mut host, center(&apply), size, &i18n);
    assert_eq!(applied.get(), 1);
    let out = host.take_outbox();
    assert_eq!(
        out.len(),
        1,
        "the applied draft is queued with its revision"
    );
    assert_eq!(out[0].0, Some(4));

    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    assert!(
        button(&nodes, Message::SettingsApply).is_none(),
        "a clean draft hides the bar"
    );

    state.set(DraftState::Invalid(Message::InvalidPowerSettings));
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let apply = button(&nodes, Message::SettingsApply).expect("an invalid draft keeps the bar");
    click_at(&mut ui, &mut host, center(&apply), size, &i18n);
    assert_eq!(applied.get(), 1, "an invalid draft cannot be applied");
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let revert = button(&nodes, Message::SettingsRevert).unwrap();
    click_at(&mut ui, &mut host, center(&revert), size, &i18n);
    assert_eq!(reverted.get(), 1);
}

#[test]
fn search_filters_by_title_id_and_keyword() {
    let i18n = Localizer::new("en-US");
    let mut host = connected();
    let total = host.visible_modules(&i18n).len();
    host.set_search("mon");
    let ids: Vec<_> = host
        .visible_modules(&i18n)
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert!(ids.contains(&"display"), "{ids:?}");
    host.set_search("zzz-nothing");
    assert!(host.visible_modules(&i18n).is_empty());
    assert!(!host.activate_first_result(&i18n));
    assert!(host.clear_search());
    assert_eq!(host.visible_modules(&i18n).len(), total);
    assert!(!host.clear_search());
}

#[test]
fn enter_in_search_opens_the_first_result() {
    let i18n = Localizer::new("en-US");
    let mut host = connected();
    host.set_search("dock");
    assert!(host.activate_first_result(&i18n));
    assert_eq!(host.selected(), ModuleId::new("dock"));
}

#[test]
fn a_rejection_raises_a_notice_that_navigation_clears() {
    let mut host = connected();
    host.rejected("revision conflict".into());
    assert_eq!(
        host.notice().map(|n| n.detail.as_str()),
        Some("revision conflict")
    );
    host.navigate("power");
    assert!(host.notice().is_none());
}

#[test]
fn the_snapshot_drives_the_scheme_and_text_scale() {
    let mut host = SettingsHost::new(None);
    let mut light = snapshot(1);
    light.preferences.color_scheme = tessera_desktop::settings::ColorScheme::Light;
    light.preferences.text_scale = 1.25;
    host.apply_snapshot(light);
    assert!(host.design().is_light());
    assert!((host.text_scale() - 1.25).abs() < f32::EPSILON);
}

#[test]
fn queued_multi_action_batch_chains_expected_revisions_sequentially() {
    let mut host = SettingsHost::new(None);
    host.apply_snapshot(snapshot(7));

    host.queue(SettingsAction::SetDesktopPreferences {
        preferences: tessera_desktop::settings::DesktopPreferences::default(),
    });
    host.queue(SettingsAction::SetWallpaper {
        settings: tessera_desktop::settings::WallpaperSettings {
            mode: tessera_desktop::settings::WallpaperMode::Video,
            source: Some("tests/fixtures/wallpapers/wallpaper.mp4".into()),
            ..Default::default()
        },
    });

    let outbox = host.take_outbox();
    assert_eq!(outbox.len(), 2);
    assert_eq!(outbox[0].0, Some(7));
    assert_eq!(outbox[1].0, Some(8));
    assert!(matches!(
        outbox[0].1,
        SettingsAction::SetDesktopPreferences { .. }
    ));
    assert!(matches!(outbox[1].1, SettingsAction::SetWallpaper { .. }));
}

#[test]
fn vista_title_tracks_the_localized_page() {
    let mut host = SettingsHost::new(Some("appearance"));
    let en = Localizer::new("en-US");
    let zh = Localizer::new("zh-CN");
    let first = host.window_title(&en);
    assert!(first.contains("Appearance"));
    assert!(host.navigate("display"));
    assert_ne!(first, host.window_title(&en));
    assert!(host.window_title(&en).contains("Display"));
    assert!(host.window_title(&zh).contains(zh.text(Message::Settings)));
}

#[test]
fn sound_page_toggles_only_the_selected_category_in_both_locales() {
    for locale in ["zh-CN", "en-US"] {
        let i18n = Localizer::new(locale);
        let size = (1080., 900.);
        let mut host = connected();
        assert!(host.navigate("sound"));
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let target = nodes
            .iter()
            .find(|n| {
                n.role == A11yRole::Checkbox
                    && n.name.as_deref() == Some(i18n.text(Message::SoundWorkspaces))
            })
            .unwrap();
        click_at(&mut ui, &mut host, center(target), size, &i18n);
        assert!(!host.pending_sound_drag());
        assert_eq!(
            host.take_outbox(),
            vec![(
                Some(1),
                SettingsAction::SetSounds {
                    settings: tessera_desktop::settings::SoundConfig {
                        workspaces: true,
                        ..Default::default()
                    }
                }
            )]
        );
    }
}

#[test]
fn dragging_sound_gain_coalesces_to_one_revision() {
    let mut host = connected();
    let mut settings = snapshot(1).sounds;
    for volume in [30, 25, 15] {
        settings.volume = volume;
        host.queue(SettingsAction::SetSounds { settings });
        assert!(host.pending_sound_drag());
    }
    assert_eq!(
        host.take_outbox(),
        vec![(Some(1), SettingsAction::SetSounds { settings })]
    );
}

#[test]
fn returning_to_initial_gain_cancels_only_an_unsent_drag() {
    let mut host = connected();
    let original = snapshot(1).sounds;
    let mut settings = original;
    settings.volume = 15;
    host.queue(SettingsAction::SetSounds { settings });
    host.queue(SettingsAction::SetSounds { settings: original });
    assert!(!host.has_outbox());

    host.queue(SettingsAction::SetSounds { settings });
    assert_eq!(host.take_outbox().len(), 1);
    host.queue(SettingsAction::SetSounds { settings: original });
    assert_eq!(host.take_outbox().len(), 1);
}

#[test]
fn appearance_preview_follows_the_visible_page_without_publishing_a_draft() {
    let i18n = Localizer::new("en-US");
    let size = (1080.0, 760.0);
    let mut host = connected();
    host.navigate("appearance");
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let light = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some(i18n.text(Message::PreferLight)))
        .expect("light scheme");
    click_at(&mut ui, &mut host, center(light), size, &i18n);
    assert!(host.design().is_light());
    assert!(!host.has_outbox());
    host.navigate("display");
    assert!(!host.design().is_light());
    host.navigate("appearance");
    assert!(host.design().is_light());
    host.revert_selected();
    assert!(!host.design().is_light());
    assert!(!host.has_outbox());
}

#[test]
fn preset_changes_preview_without_publishing_and_apply_only_the_name() {
    let i18n = Localizer::new("en-US");
    let size = (1080., 760.);
    let mut host = connected();
    host.navigate("appearance");
    let mut ui = optics_ui::Ui::headless().unwrap();
    let idle = optics_ui::Input::new(size, 0.016);
    present(&mut ui, &mut host, &idle, size, &i18n);
    let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
    let forest = nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Forest"))
        .unwrap();
    let initial = *host.design();
    click_at(&mut ui, &mut host, center(forest), size, &i18n);
    assert_ne!(
        host.design().colors.application_accent,
        initial.colors.application_accent
    );
    assert!(!host.has_outbox());
    host.apply_selected();
    let actions = host.take_outbox();
    assert!(
        matches!(&actions[0].1,SettingsAction::SetDesktopPreferences{preferences} if preferences.theme.as_deref()==Some("forest"))
    );
}
