//! Typed chrome orchestration for the supervised desktop shell process
//! (ADR-0297, ADR-0349).
//!
//! `tessera-shell` is a component-agnostic chrome host. This module owns the
//! `tessera-shell-client` product composition: mutual exclusion between the
//! immersive Dial/Echo sheet and Pivot, banner suppression when notification
//! history is open, and feature-gated access to optional chrome crates.

use tessera_desktop::dock::DockPosition;
use tessera_launch_services::DesktopEntrySpec;
use tessera_shell::Shell;
use tessera_shell::component::PinAction;
#[cfg(feature = "chrome-dial")]
use tessera_shell_dial::Dial;
#[cfg(feature = "chrome-dock")]
use tessera_shell_dock::Dock;
#[cfg(feature = "chrome-pivot")]
use tessera_shell_pivot::Pivot;
use tessera_shell_skylight::{BatteryAlert, BatteryAlertParams, OsdParams, Skylight};

#[cfg(feature = "chrome-dial")]
pub fn dial_active(shell: &Shell) -> bool {
    shell.component::<Dial>().is_some_and(Dial::is_dial_active)
}

pub fn sheet_active(shell: &Shell) -> bool {
    #[cfg(feature = "chrome-dial")]
    {
        shell.component::<Dial>().is_some_and(Dial::is_sheet_active)
    }
    #[cfg(not(feature = "chrome-dial"))]
    {
        let _ = shell;
        false
    }
}

pub fn toggle_dial(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        if !dial_active(shell) {
            close_pivot(shell);
        }
        shell.with_component_events::<Dial, _>(Dial::toggle_dial);
        shell.dismiss_banners_if_suppressed();
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

pub fn open_dial(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        close_pivot(shell);
        shell.with_component_events::<Dial, _>(Dial::open_dial);
        shell.dismiss_banners_if_suppressed();
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

pub fn close_dial(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        shell.with_component_events::<Dial, _>(Dial::close_dial);
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

pub fn toggle_echo(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        if !shell.component::<Dial>().is_some_and(Dial::is_echo_active) {
            close_pivot(shell);
        }
        shell.with_component_events::<Dial, _>(Dial::toggle_echo);
        shell.dismiss_banners_if_suppressed();
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

pub fn open_echo(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        close_pivot(shell);
        shell.with_component_events::<Dial, _>(Dial::open_echo);
        shell.dismiss_banners_if_suppressed();
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

pub fn close_echo(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        shell.with_component_events::<Dial, _>(Dial::close_echo);
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

#[cfg(feature = "chrome-pivot")]
fn close_sheet(shell: &mut Shell) {
    #[cfg(feature = "chrome-dial")]
    {
        shell.with_component_events::<Dial, _>(Dial::close_sheet);
    }
    #[cfg(not(feature = "chrome-dial"))]
    let _ = shell;
}

pub fn toggle_pivot(shell: &mut Shell) {
    #[cfg(feature = "chrome-pivot")]
    {
        if !shell.component::<Pivot>().is_some_and(Pivot::is_active) {
            close_sheet(shell);
        }
        shell.with_component_mut::<Pivot, _>(Pivot::toggle);
    }
    #[cfg(not(feature = "chrome-pivot"))]
    let _ = shell;
}

pub fn open_pivot(shell: &mut Shell) {
    #[cfg(feature = "chrome-pivot")]
    {
        close_sheet(shell);
        shell.with_component_mut::<Pivot, _>(Pivot::open);
    }
    #[cfg(not(feature = "chrome-pivot"))]
    let _ = shell;
}

pub fn close_pivot(shell: &mut Shell) {
    #[cfg(feature = "chrome-pivot")]
    {
        shell.with_component_mut::<Pivot, _>(Pivot::close);
    }
    #[cfg(not(feature = "chrome-pivot"))]
    let _ = shell;
}

pub fn set_desktop_entries(shell: &mut Shell, entries: &[DesktopEntrySpec]) {
    #[cfg(feature = "chrome-pivot")]
    {
        shell.with_component_mut::<Pivot, _>(|pivot| pivot.set_desktop_entries(entries));
    }
    #[cfg(not(feature = "chrome-pivot"))]
    let _ = (shell, entries);
}

pub fn take_entry_invocations(shell: &mut Shell) -> Vec<(String, String)> {
    #[cfg(feature = "chrome-pivot")]
    {
        shell
            .component_mut::<Pivot>()
            .map(Pivot::take_entry_invocations)
            .unwrap_or_default()
    }
    #[cfg(not(feature = "chrome-pivot"))]
    {
        let _ = shell;
        Vec::new()
    }
}

pub fn toggle_skylight(shell: &mut Shell) {
    shell.with_component_mut::<Skylight, _>(Skylight::toggle);
}

pub fn open_skylight(shell: &mut Shell) {
    shell.with_component_mut::<Skylight, _>(Skylight::open);
}

pub fn close_skylight(shell: &mut Shell) {
    shell.with_component_mut::<Skylight, _>(Skylight::close);
}

pub fn show_osd(shell: &mut Shell, params: OsdParams) {
    shell.with_component_mut::<Skylight, _>(|skylight| skylight.show_osd(params));
}

pub fn take_open_dial(shell: &mut Shell) -> bool {
    shell
        .component_mut::<Skylight>()
        .is_some_and(Skylight::take_open_dial)
}

pub fn start_battery_alert(shell: &mut Shell, params: BatteryAlertParams) {
    shell.with_component_mut::<BatteryAlert, _>(|alert| alert.start(params));
}

pub fn cancel_battery_alert(shell: &mut Shell) {
    shell.with_component_mut::<BatteryAlert, _>(BatteryAlert::cancel);
}

pub fn summon_dock(shell: &mut Shell, edge: DockPosition) {
    #[cfg(feature = "chrome-dock")]
    {
        shell.with_component_mut::<Dock, _>(|dock| dock.summon(Some(edge)));
    }
    #[cfg(not(feature = "chrome-dock"))]
    let _ = (shell, edge);
}

pub fn take_dock_pin_actions(shell: &mut Shell) -> Vec<PinAction> {
    #[cfg(feature = "chrome-dock")]
    {
        shell
            .component_mut::<Dock>()
            .map(Dock::take_pin_actions)
            .unwrap_or_default()
    }
    #[cfg(not(feature = "chrome-dock"))]
    {
        let _ = shell;
        Vec::new()
    }
}

pub fn take_dock_reorder(shell: &mut Shell) -> Option<Vec<String>> {
    #[cfg(feature = "chrome-dock")]
    {
        shell.component_mut::<Dock>().and_then(Dock::take_reorder)
    }
    #[cfg(not(feature = "chrome-dock"))]
    {
        let _ = shell;
        None
    }
}

pub fn take_dock_position(shell: &mut Shell) -> Option<DockPosition> {
    #[cfg(feature = "chrome-dock")]
    {
        shell.component_mut::<Dock>().and_then(Dock::take_position)
    }
    #[cfg(not(feature = "chrome-dock"))]
    {
        let _ = shell;
        None
    }
}

pub fn take_toggle_pivot(shell: &mut Shell) -> bool {
    #[cfg(feature = "chrome-dock")]
    {
        shell
            .component_mut::<Dock>()
            .is_some_and(Dock::take_toggle_pivot)
    }
    #[cfg(not(feature = "chrome-dock"))]
    {
        let _ = shell;
        false
    }
}

pub fn take_toggle_vista(shell: &mut Shell) -> bool {
    #[cfg(feature = "chrome-dock")]
    {
        shell
            .component_mut::<Dock>()
            .is_some_and(Dock::take_toggle_vista)
    }
    #[cfg(not(feature = "chrome-dock"))]
    {
        let _ = shell;
        false
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "chrome-dial")]
    use std::sync::{Arc, Mutex};

    #[cfg(feature = "chrome-dial")]
    use tessera_desktop::notify::NotificationQueue;
    use tessera_desktop::window::SpaceUse;
    use tessera_shell::CompositionRequirements;
    use tessera_shell_echo::EchoToast;
    use tessera_shell_preview::testing::{input_at, present};

    use super::*;

    fn shell_client_stack() -> Shell {
        let mut shell = Shell::headless().unwrap();
        #[cfg(feature = "chrome-dock")]
        shell.add(Box::new(Dock::new()));
        shell.add(Box::new(Skylight::new()));
        shell.add(Box::new(EchoToast::new()));
        #[cfg(feature = "chrome-pivot")]
        shell.add(Box::new(Pivot::new()));
        #[cfg(feature = "chrome-dial")]
        shell.add(Box::new(Dial::headless(Arc::new(Mutex::new(
            NotificationQueue::new(u64::MAX),
        )))));
        shell.add(Box::new(BatteryAlert::new()));
        shell
    }

    #[test]
    fn idle_shell_client_chrome_never_blocks_direct_scanout() {
        let shell = shell_client_stack();
        assert_eq!(
            shell.idle_composition_violations(),
            Vec::<&str>::new(),
            "shell-client transient chrome claims visible pixels while idle"
        );
    }

    #[test]
    fn fullscreen_client_leaves_no_shell_client_composition_requirement() {
        let mut shell = shell_client_stack();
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
    fn idle_shell_client_chrome_stays_quiescent_across_frames() {
        let display = (1920.0, 1080.0);
        let mut shell = shell_client_stack();
        let idle = input_at(display, 1.0 / 60.0, (960.0, 540.0));

        let mut settled = false;
        for _ in 0..90 {
            shell.prepare_frame(&idle);
            present(&mut shell);
            if !shell.anim_pending()
                && !shell.damage_pending()
                && shell.next_animation_deadline().is_none()
            {
                settled = true;
                break;
            }
        }
        assert!(
            settled,
            "shell-client chrome failed to reach startup quiescence within 90 frames: \
             anim_pending={}, damage_pending={}, next_deadline={:?}",
            shell.anim_pending(),
            shell.damage_pending(),
            shell.next_animation_deadline()
        );

        for frame in 0..60 {
            shell.prepare_frame(&idle);
            present(&mut shell);
            assert!(
                shell.idle_composition_violations().is_empty(),
                "frame {frame}: unexpected idle composition violation: {:?}",
                shell.idle_composition_violations()
            );
            assert!(
                !shell.anim_pending(),
                "frame {frame}: idle shell must not keep anim_pending alive"
            );
            assert!(
                !shell.damage_pending(),
                "frame {frame}: idle shell must not keep damage_pending alive"
            );
            assert!(
                shell.next_animation_deadline().is_none(),
                "frame {frame}: idle shell must not schedule animation wakeups"
            );
        }
    }

    #[cfg(feature = "chrome-dial")]
    #[test]
    fn notification_history_consumes_banners_even_on_a_quick_open_and_close() {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(EchoToast::new()));
        shell.add(Box::new(Dial::headless(Arc::new(Mutex::new(
            NotificationQueue::new(u64::MAX),
        )))));
        shell.set_reduced_motion(true);
        let n = tessera_desktop::notify::Notification {
            id: 1,
            summary: "Ready".into(),
            body: String::new(),
            app_id: None,
            external_id: None,
            at_ms: 0,
        };
        shell.post_notification(&n);
        assert!(shell.next_animation_deadline().is_some());
        open_echo(&mut shell);
        shell.post_notification(&n);
        close_echo(&mut shell);
        assert!(shell.next_animation_deadline().is_none());
        shell.post_notification(&n);
        assert!(shell.next_animation_deadline().is_some());
    }

    #[cfg(all(feature = "chrome-dial", feature = "chrome-pivot"))]
    #[test]
    fn dial_and_pivot_are_mutually_exclusive() {
        let mut shell = shell_client_stack();
        open_dial(&mut shell);
        assert!(dial_active(&shell));
        assert!(!shell.component::<Pivot>().is_some_and(Pivot::is_active));

        open_pivot(&mut shell);
        assert!(shell.component::<Pivot>().is_some_and(Pivot::is_active));
        assert!(!sheet_active(&shell));

        open_echo(&mut shell);
        assert!(sheet_active(&shell));
        assert!(!shell.component::<Pivot>().is_some_and(Pivot::is_active));
    }
}
