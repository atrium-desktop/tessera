//! Shared headless test helpers for chrome component invariant testing.
//!
//! Kept in dev-only `tessera-shell-preview` so production `tessera-shell` carries
//! zero test-harness code while every component crate and host process shares
//! one authoritative implementation of the input-region and idle-convergence
//! assertions.

use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_shell::{Chrome, Input, Shell};

/// Activate the pending scene of a headless [`Shell`] without drawing to a GPU
/// canvas, mirroring the second half of [`Shell::submit`].
pub fn present(shell: &mut Shell) {
    let _ = shell.activate_scene();
}

/// Construct a pointer-positioned [`Input`] snapshot for one headless frame.
#[must_use]
pub fn input_at(display: (f32, f32), dt: f32, cursor: (f32, f32)) -> Input {
    let mut input = Input::new(display, dt);
    input.set_cursor(cursor.0, cursor.1);
    input
}

/// Verify that every point where `component` captures the pointer lies inside
/// its declared [`Chrome::input_region`] (ADR-0297).
pub fn assert_input_region_covers_capture(component: &dyn Chrome, display: (f32, f32)) {
    let workspaces = WorkspaceSnapshot {
        outputs: Vec::new(),
    };
    let region = component.input_region(display, &[], &workspaces);
    let inside = |x: f32, y: f32| {
        region
            .iter()
            .any(|r| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h)
    };
    let mut y = 0.0;
    while y < display.1 {
        let mut x = 0.0;
        while x < display.0 {
            if component.captures_pointer(x, y, display, &[], &workspaces) {
                assert!(
                    inside(x, y),
                    "{} captures ({x}, {y}) outside its input region {region:?}",
                    component.chrome_name()
                );
            }
            x += 7.0;
        }
        y += 7.0;
    }
}

/// Advance a headless [`Shell`] until it converges to zero animations, zero
/// pending damage, zero composition, zero scheduled wakeups, and an empty input
/// region within `max_frames`.
pub fn assert_converges_to_idle(
    label: &str,
    shell: &mut Shell,
    display: (f32, f32),
    cursor: (f32, f32),
    dt: f32,
    max_frames: usize,
) {
    for _ in 0..max_frames {
        let step_dt = if shell.anim_pending() || shell.damage_pending() {
            dt
        } else if let Some(deadline) = shell.next_animation_deadline() {
            shell.mark_dirty();
            deadline.as_secs_f32().max(dt)
        } else if shell.is_dirty() {
            dt
        } else {
            break;
        };
        shell.prepare_frame(&input_at(display, step_dt, cursor));
        present(shell);
        if !shell.anim_pending()
            && !shell.damage_pending()
            && !shell.requires_composition()
            && shell.next_animation_deadline().is_none()
            && shell.input_region(display).is_empty()
        {
            return;
        }
    }
    if !shell.anim_pending()
        && !shell.damage_pending()
        && !shell.requires_composition()
        && shell.next_animation_deadline().is_none()
        && shell.input_region(display).is_empty()
    {
        return;
    }
    panic!(
        "{label} failed to converge to idle within {max_frames} frames: \
         anim_pending={}, damage_pending={}, requires_composition={}, \
         next_deadline={:?}, input_region={:?}",
        shell.anim_pending(),
        shell.damage_pending(),
        shell.requires_composition(),
        shell.next_animation_deadline(),
        shell.input_region(display),
    );
}
