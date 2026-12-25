//! Compositor-owned trusted and scene-dependent chrome surfaces (ADR-0297, ADR-0349).
//!
//! Only the `tessera` compositor binary links this crate:
//! - Scene-dependent / compositor-live surfaces: [`Vista`], [`Reel`], [`Ink`],
//!   [`Aperture`], [`HotZones`], [`PrivacyIndicator`].
//! - Trusted authority & security surfaces: [`AgentFeedback`],
//!   [`ControlledWindowGuard`], [`AppPicker`], [`SecretPrompt`],
//!   [`ConfirmPrompt`], [`CapabilityPrompt`].

pub mod layout;
pub mod preview;
pub mod types;

mod agent_feedback;
mod aperture;
mod app_picker;
mod capability_prompt;
mod confirm_prompt;
mod controlled_window_guard;
mod hot_zones;
mod ink;
mod privacy_indicator;
mod reel;
mod secret_prompt;
mod vista;

pub use agent_feedback::AgentFeedback;
pub use aperture::Aperture;
pub use app_picker::AppPicker;
pub use capability_prompt::CapabilityPrompt;
pub use confirm_prompt::ConfirmPrompt;
pub use controlled_window_guard::ControlledWindowGuard;
pub use hot_zones::HotZones;
pub use ink::{Ink, InkAction, InkMode, InkStroke, InkText, InkTool};
pub use preview::{PreviewCard, ReelPresentation};
pub use privacy_indicator::PrivacyIndicator;
pub use reel::Reel;
pub use secret_prompt::SecretPrompt;
pub use types::{
    AgentActivity, AgentInputKind, AppPickParams, CapabilityFamily, CapabilityGroup,
    CapabilityPickParams, CapabilityPickResult, ConfirmAnswer, ConfirmPickParams, ConfirmPickStyle,
    InteractionDomainIntent, MirrorMove, PickerMode, SecretPromptParams, VistaPickMode,
};
pub use vista::Vista;

#[cfg(test)]
mod tests {
    use tessera_desktop::hot_zone::HotZonePolicy;
    use tessera_desktop::window::{SpaceUse, Window, WindowId};
    use tessera_primitives::input::{KeyChar, Mods, XKB_KEY_Escape};
    use tessera_shell::{CompositionRequirements, Shell, SystemStatus};
    use tessera_shell_preview::testing::{assert_converges_to_idle, input_at, present};

    use super::*;

    fn compositor_chrome_shell() -> Shell {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(ControlledWindowGuard::new()));
        shell.add(Box::new(Vista::new()));
        shell.add(Box::new(Aperture::new()));
        shell.add(Box::new(AppPicker::new()));
        shell.add(Box::new(SecretPrompt::new()));
        shell.add(Box::new(ConfirmPrompt::new()));
        shell.add(Box::new(CapabilityPrompt::new()));
        shell.add(Box::new(HotZones::new(HotZonePolicy::default())));
        shell.add(Box::new(Reel::new()));
        shell.add(Box::new(Ink::new()));
        shell.add(Box::new(PrivacyIndicator::new()));
        shell
    }

    #[test]
    fn idle_compositor_chrome_never_blocks_direct_scanout() {
        let shell = compositor_chrome_shell();
        assert_eq!(
            shell.idle_composition_violations(),
            Vec::<&str>::new(),
            "compositor chrome claims visible pixels while idle and would block direct scanout"
        );
    }

    #[test]
    fn a_live_capture_outranks_direct_scanout_and_settles() {
        let display = (1536.0, 960.0);
        let mut shell = compositor_chrome_shell();
        shell.set_space_use(SpaceUse::Fullscreen);
        shell.set_system_status(SystemStatus {
            microphone_active: true,
            ..SystemStatus::default()
        });
        let requirements = shell.composition_requirements(display);
        assert!(requirements.visible_pixels);
        assert_eq!(requirements.blocker, Some("PrivacyIndicator"));

        let center = (display.0 * 0.5, display.1 * 0.5);
        let mut settled = false;
        for _ in 0..32 {
            shell.prepare_frame(&input_at(display, 1.0 / 60.0, center));
            present(&mut shell);
            if !shell.anim_pending()
                && !shell.damage_pending()
                && shell.next_animation_deadline().is_none()
            {
                settled = true;
                break;
            }
        }
        assert!(settled, "a static indicator owes no frames");
        assert!(shell.requires_composition(), "and stays on screen");
        assert!(
            shell.input_region(display).is_empty(),
            "it never takes the pointer"
        );

        shell.set_system_status(SystemStatus::default());
        assert_converges_to_idle(
            "PrivacyIndicator",
            &mut shell,
            display,
            center,
            1.0 / 60.0,
            32,
        );
        assert_eq!(
            shell.composition_requirements(display),
            CompositionRequirements::default()
        );
    }

    #[test]
    fn fullscreen_client_leaves_no_compositor_chrome_requirement() {
        let mut shell = compositor_chrome_shell();
        shell.set_space_use(SpaceUse::Fullscreen);
        let requirements = shell.composition_requirements((1536.0, 960.0));
        assert_eq!(
            requirements,
            CompositionRequirements::default(),
            "blocker: {:?}",
            requirements.blocker
        );
        assert!(!shell.requires_composition());
    }

    #[test]
    fn every_compositor_chrome_converges_to_zero_composition_and_idle() {
        let display = (1920.0, 1080.0);
        let center = (960.0, 540.0);
        let dt = 1.0 / 60.0;

        // Vista (open -> close)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(Vista::new()));
            assert_eq!(shell.component::<Vista>().and_then(Vista::reveal), None);
            shell.with_component_mut::<Vista, _>(Vista::toggle);
            assert!(shell.component::<Vista>().and_then(Vista::reveal).is_some());
            for _ in 0..10 {
                shell.prepare_frame(&input_at(display, dt, center));
                present(&mut shell);
            }
            assert!(shell.requires_composition(), "Vista should be visible");
            assert!(shell.compositor_catalog_visible());
            shell.with_component_mut::<Vista, _>(Vista::toggle);
            assert!(!shell.component::<Vista>().is_some_and(Vista::is_active));
            assert!(shell.component::<Vista>().and_then(Vista::reveal).is_some());
            assert!(shell.compositor_catalog_visible());
            assert_converges_to_idle("Vista", &mut shell, display, center, dt, 180);
            assert_eq!(shell.component::<Vista>().and_then(Vista::reveal), None);
        }

        // Reel (immediate cancel + visible fade-out + last-window close)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(Reel::new()));
            shell.with_component_mut::<Reel, _>(Reel::start);
            shell.prepare_frame(&input_at(display, dt, center));
            shell.with_component_mut::<Reel, _>(Reel::finish);
            assert_converges_to_idle("Reel(immediate)", &mut shell, display, center, dt, 60);

            let w1 = Window::new(WindowId(1));
            let w2 = Window::new(WindowId(2));
            let order = [w1.id, w2.id];
            let windows = [w1, w2];
            let output_rect =
                tessera_primitives::Rect::new(0, 0, display.0 as i32, display.1 as i32);
            shell.set_windows(windows.to_vec(), true, true);
            shell.with_component_mut::<Reel, _>(Reel::start);
            for _ in 0..8 {
                let input = input_at(display, dt, center);
                let _ = shell.with_component_mut::<Reel, _>(|reel| {
                    reel.prepare(&input, output_rect, &windows, &order, Some(order[0]))
                });
                shell.prepare_frame(&input);
                present(&mut shell);
            }
            assert!(
                shell.requires_composition(),
                "Reel should be visible after prepare"
            );
            assert!(shell.compositor_catalog_visible());
            shell.with_component_mut::<Reel, _>(Reel::finish);
            let mut settled = false;
            for _ in 0..120 {
                let input = input_at(display, dt, center);
                let _ = shell.with_component_mut::<Reel, _>(|reel| {
                    reel.prepare(&input, output_rect, &windows, &order, Some(order[0]))
                });
                shell.prepare_frame(&input);
                present(&mut shell);
                if !shell.anim_pending()
                    && !shell.damage_pending()
                    && !shell.requires_composition()
                    && shell.input_region(display).is_empty()
                {
                    settled = true;
                    break;
                }
            }
            assert!(
                settled,
                "Reel(fade-out) failed to converge: anim_pending={}, requires_composition={}",
                shell.anim_pending(),
                shell.requires_composition()
            );

            shell.set_windows(windows.to_vec(), true, true);
            shell.with_component_mut::<Reel, _>(Reel::start);
            let open_input = input_at(display, dt, center);
            assert!(
                shell
                    .with_component_mut::<Reel, _>(|reel| {
                        reel.prepare(&open_input, output_rect, &windows, &order, Some(order[0]))
                    })
                    .flatten()
                    .is_some()
            );
            shell.prepare_frame(&open_input);
            present(&mut shell);
            assert!(shell.component::<Reel>().is_some_and(Reel::is_active));
            assert!(shell.requires_composition());

            shell.set_windows(Vec::new(), false, true);
            let empty_input = input_at(display, dt, center);
            assert!(
                shell
                    .with_component_mut::<Reel, _>(|reel| {
                        reel.prepare(&empty_input, output_rect, &[], &[], None)
                    })
                    .flatten()
                    .is_none()
            );
            assert!(!shell.component::<Reel>().is_some_and(Reel::is_active));
            shell.prepare_frame(&empty_input);
            present(&mut shell);
            assert!(!shell.anim_pending());
            assert!(!shell.requires_composition());
            assert!(shell.input_region(display).is_empty());
        }

        // AppPicker (start -> cancel)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(AppPicker::new()));
            shell.with_component_mut::<AppPicker, _>(|picker| {
                picker.start(AppPickParams {
                    choices: vec!["foot.desktop".into()],
                    subject: Some("Choose app".into()),
                    last_choice: None,
                });
            });
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(shell.requires_composition(), "AppPicker should be visible");
            assert!(shell.compositor_catalog_visible());
            shell.with_component_mut::<AppPicker, _>(AppPicker::force_cancel);
            assert_converges_to_idle("AppPicker", &mut shell, display, center, dt, 60);
        }

        // SecretPrompt, ConfirmPrompt, CapabilityPrompt (start -> cancel)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(SecretPrompt::new()));
            shell.with_component_mut::<SecretPrompt, _>(|prompt| {
                prompt.start(SecretPromptParams {
                    title: "Unlock".into(),
                    reason: Some("Access keyring".into()),
                });
            });
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "SecretPrompt should be visible"
            );
            shell.with_component_mut::<SecretPrompt, _>(SecretPrompt::force_cancel);
            assert_converges_to_idle("SecretPrompt", &mut shell, display, center, dt, 60);
        }
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(ConfirmPrompt::new()));
            shell.with_component_mut::<ConfirmPrompt, _>(|prompt| {
                prompt.start(ConfirmPickParams {
                    title: "Confirm".into(),
                    body: "Proceed?".into(),
                    accept_label: None,
                    remember_label: None,
                    style: ConfirmPickStyle::YesNo,
                });
            });
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "ConfirmPrompt should be visible"
            );
            shell.with_component_mut::<ConfirmPrompt, _>(ConfirmPrompt::force_cancel);
            assert_converges_to_idle("ConfirmPrompt", &mut shell, display, center, dt, 60);
        }
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(CapabilityPrompt::new()));
            shell.with_component_mut::<CapabilityPrompt, _>(|prompt| {
                prompt.start(CapabilityPickParams {
                    title: "Grant capabilities".into(),
                    warning: None,
                    families: Vec::new(),
                });
            });
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "CapabilityPrompt should be visible"
            );
            shell.with_component_mut::<CapabilityPrompt, _>(CapabilityPrompt::force_cancel);
            assert_converges_to_idle("CapabilityPrompt", &mut shell, display, center, dt, 60);
        }

        // Aperture (interactive Escape and IPC picker cancel)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(Aperture::new()));
            shell.with_component_mut::<Aperture, _>(Aperture::start);
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(shell.requires_composition(), "Aperture should be visible");
            shell.key_char(KeyChar {
                keysym: XKB_KEY_Escape,
                ch: None,
                mods: Mods::NONE,
            });
            assert_converges_to_idle("Aperture(escape)", &mut shell, display, center, dt, 60);

            shell.with_component_mut::<Aperture, _>(|a| a.start_pick(PickerMode::Region));
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "Aperture(picker) should be visible"
            );
            shell.with_component_mut::<Aperture, _>(Aperture::cancel_pick);
            assert_converges_to_idle("Aperture(cancel_pick)", &mut shell, display, center, dt, 60);
        }

        // ControlledWindowGuard (read-only guarded window mapped -> unmapped)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(ControlledWindowGuard::new()));
            let mut guarded = Window::new(WindowId(42));
            guarded.read_only = true;
            guarded.position = tessera_primitives::Point { x: 100, y: 100 };
            guarded.size = tessera_primitives::Size { w: 400, h: 300 };
            shell.set_windows(vec![guarded], true, true);
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "ControlledWindowGuard should compose while a guarded window is visible"
            );
            shell.set_windows(Vec::new(), true, true);
            assert_converges_to_idle("ControlledWindowGuard", &mut shell, display, center, dt, 60);
        }

        // HotZones (edge approach -> retreat to center)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(HotZones::new(HotZonePolicy::default())));
            for _ in 0..15 {
                shell.prepare_frame(&input_at(display, dt, (960.0, 1079.0)));
                present(&mut shell);
            }
            assert_converges_to_idle("HotZones", &mut shell, display, center, dt, 180);
        }

        // Ink (toggle -> pin -> clear -> destroy)
        {
            let mut shell = Shell::headless().unwrap();
            shell.add(Box::new(Ink::new()));
            assert!(!shell.requires_composition());
            shell.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(shell.requires_composition(), "Ink(editing) should compose");
            shell.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "Ink(pinned) must remain visible"
            );
            assert!(
                !shell.captures_pointer_at(center.0, center.1, display),
                "Ink(pinned) must pass pointer through"
            );
            shell.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Clear));
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(
                shell.requires_composition(),
                "Ink(clear) must not destroy the canvas"
            );
            shell.with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Destroy));
            assert_converges_to_idle("Ink", &mut shell, display, center, dt, 10);
        }
    }
}
