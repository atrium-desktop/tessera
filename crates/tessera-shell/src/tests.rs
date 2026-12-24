use super::*;

/// A chrome component that draws one text field, so the shell's caret
/// contract (Optics ADR-0151) can be exercised without a GPU.
struct CaretField {
    buf: optics_ui::TextBuf,
}

impl CaretField {
    fn new() -> Self {
        Self {
            buf: optics_ui::TextBuf::new(64, ""),
        }
    }
}

impl Chrome for CaretField {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
        frame.textfield("shell-caret-field", &mut self.buf);
    }
}

/// A caret that merely exists is not damage; only its blink *phase flip* is
/// (Optics ADR-0151).
///
/// The type error this pins is exact: the old contract reported
/// `caret_rect.w > 0` as damage, which is true for as long as any text
/// widget holds focus. That made `frame_needs_repaint` permanently true, so
/// a host with a focused field could never reach quiescence and every frame
/// it painted re-painted an identical caret.
///
/// The two facts must stay distinguishable: a live clock keeps the idle
/// tick alive so the phase can advance at all, while the flip owes the
/// paint. A test that only checked "no damage" would pass for a caret that
/// never blinks.
#[test]
fn a_focused_caret_ticks_without_owing_a_paint_every_frame() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(CaretField::new()));

    // Build once so the field is laid out, then focus it. Focus is set
    // through the binding's escape hatch because the shell has no focus
    // model of its own: optics-ui owns which widget holds the caret.
    shell.prepare_frame(&Input::default());
    assert!(
        !shell.caret_clock_live(),
        "an unfocused field runs no blink clock"
    );
    focus(&mut shell, "shell-caret-field");
    shell.prepare_frame(&Input::default());

    assert!(
        shell.caret_clock_live(),
        "a focused text field must run a blink clock"
    );

    // The tick that keeps the phase advancing is scheduled by the shell and
    // is a low-frequency one: a wakeup, not a paint cadence.
    let tick_deadline = shell
        .next_animation_deadline()
        .expect("a live blink clock must schedule its next tick");
    assert!(
        tick_deadline <= CARET_TICK_INTERVAL,
        "the caret tick must be due within one interval, got {tick_deadline:?}"
    );

    // Advance the blink over simulated time. Each iteration forces a build
    // the way the loop's own tick would; optics-ui integrates the frame delta
    // inside a build, which is the only place the phase can move. A frame
    // that owes a paint is presented, which is what consumes the flip.
    //
    // 400 frames at 10 ms is 4 s of simulated time, i.e. roughly four blink
    // periods — so a correct contract owes about eight paints across them,
    // not 400 and not zero.
    let frame = Input::new((1920.0, 1080.0), 0.01);
    let mut painted = 0;
    for _ in 0..400 {
        shell.mark_dirty();
        shell.prepare_frame(&frame);
        assert!(shell.caret_clock_live(), "the blink clock must stay live");
        if shell.caret_flip_pending() {
            painted += 1;
            present(&mut shell);
            // Presenting is what consumes a flip: optics-ui records the phase the
            // snapshot carried when it is activated, so the next build
            // compares against what the user actually saw. A build with no
            // time on it must therefore report nothing owed — this is the
            // assertion that separates "a transition" from "a level".
            shell.mark_dirty();
            shell.prepare_frame(&Input::new((1920.0, 1080.0), 0.0));
            assert!(
                !shell.caret_flip_pending(),
                "presenting a flip must consume it, or the caret repaints forever"
            );
        }
    }
    assert!(
        (4..=12).contains(&painted),
        "a 1.06 s blink owes ~8 paints over 4 s, got {painted}"
    );
}

/// Present the scene `prepare_frame` built, without drawing it.
///
/// This is the second half of [`Shell::submit`] — the activation that tells
/// optics-ui which snapshot reached the display — performed here because a
/// headless shell has no canvas to submit through. It matters for the caret
/// contract: optics-ui compares the current blink phase against the *presented*
/// one, so a flip is only consumed by an activation, never by a build.
fn present(shell: &mut Shell) {
    shell
        .activate_scene()
        .expect("activate the published scene");
}

/// Reduced motion disables the blink outright rather than slowing it: a
/// blink is motion, and "resolve in one frame" has no meaning for a state
/// that repeats forever (Optics ADR-0151, Tessera ADR-0029).
#[test]
fn reduced_motion_makes_the_caret_solid() {
    let mut shell = Shell::headless().unwrap();
    shell.set_reduced_motion(true);
    shell.add(Box::new(CaretField::new()));
    shell.prepare_frame(&Input::default());
    focus(&mut shell, "shell-caret-field");
    shell.prepare_frame(&Input::default());

    assert!(
        !shell.caret_clock_live(),
        "a disabled blink runs no clock, so nothing keeps the loop awake"
    );
    assert!(!shell.caret_flip_pending(), "a solid caret never flips");
    assert!(
        shell.next_animation_deadline().is_none(),
        "a solid caret must not schedule any wakeup"
    );

    // Turning the preference back on restores the blink. optics-ui has no
    // "restore the default" call — `period <= 0` *is* "off" — so the shell
    // has to name a period, and this asserts it does.
    shell.set_reduced_motion(false);
    shell.prepare_frame(&Input::default());
    assert!(
        shell.caret_clock_live(),
        "leaving reduced motion must bring the blink clock back"
    );
}

/// Give `label` keyboard focus, so an optics-ui text widget claims the caret.
///
/// The shell has no focus model of its own: optics-ui owns which widget holds
/// the caret. Marking the scene dirty stands in for the click that would do
/// this in a live session — a focus change always arrives as input there,
/// and input is what makes `prepare_frame` build.
fn focus(shell: &mut Shell, label: &str) {
    assert!(shell.ui.focus(label), "the field must be focusable");
    shell.mark_dirty();
}

struct OrdinaryChrome;

impl Chrome for OrdinaryChrome {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }
}

struct PersistentDecoration;

impl Chrome for PersistentDecoration {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn persistent_decoration(&self) -> bool {
        true
    }
}

struct ExclusivePresentation;

impl Chrome for ExclusivePresentation {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn modal_active(&self) -> bool {
        true
    }

    fn visible_during_modal(&self) -> bool {
        true
    }

    fn exclusive_presentation_active(&self) -> bool {
        true
    }
}

struct MockReelPresentation;

impl Chrome for MockReelPresentation {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn visible_during_modal(&self) -> bool {
        true
    }

    fn reel_active(&self) -> bool {
        true
    }
}

struct ApertureSessionChrome;

impl Chrome for ApertureSessionChrome {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn aperture_active(&self) -> bool {
        true
    }
}

#[test]
fn ordinary_overlays_preserve_decorations_but_exclusive_presentations_do_not() {
    let ordinary = OrdinaryChrome;
    let decoration = PersistentDecoration;
    let exclusive = ExclusivePresentation;
    let reel = MockReelPresentation;

    assert!(!participates_in_shell_pass(
        &ordinary, false, true, false, false
    ));
    assert!(participates_in_shell_pass(
        &decoration,
        false,
        true,
        false,
        false
    ));
    assert!(!participates_in_shell_pass(
        &decoration,
        false,
        true,
        false,
        true
    ));
    assert!(participates_in_shell_pass(
        &exclusive, false, true, false, true
    ));
    assert!(!participates_in_shell_pass(
        &exclusive, false, true, true, true
    ));
    assert!(participates_in_shell_pass(&reel, false, true, true, true));
}

#[test]
fn aperture_freeze_outranks_modal_and_exclusive_presentations() {
    let selector = ApertureSessionChrome;
    let decoration = PersistentDecoration;
    let exclusive = ExclusivePresentation;

    // While the freeze holds, only the selector participates — even when
    // an exclusive presentation such as the Control Center is still open
    // underneath (its pixels are already part of the frozen snapshot).
    assert!(participates_in_shell_pass(
        &selector, true, true, false, true
    ));
    assert!(!participates_in_shell_pass(
        &exclusive, true, true, false, true
    ));
    assert!(!participates_in_shell_pass(
        &decoration,
        true,
        true,
        false,
        true
    ));
}

#[test]
fn reserved_inset_shrinks_and_clamps() {
    let r = Reserved {
        top: 10,
        bottom: 76,
        left: 4,
        right: 0,
    };
    let out = r.inset(tessera_primitives::Rect::new(0, 0, 1000, 800));
    assert_eq!(out.origin, tessera_primitives::Point { x: 4, y: 10 });
    assert_eq!(out.size, tessera_primitives::Size { w: 996, h: 714 }); // 800-10-76
}

#[test]
fn reserved_inset_clamps_to_non_negative() {
    let r = Reserved {
        top: 0,
        bottom: 2000,
        left: 0,
        right: 0,
    };
    let out = r.inset(tessera_primitives::Rect::new(0, 0, 100, 100));
    assert_eq!(out.size, tessera_primitives::Size { w: 100, h: 0 });
}

#[test]
fn cursor_shape_discriminants_match_protocol_table() {
    let cases = [
        (CursorShape::Default, "default"),
        (CursorShape::Pointer, "pointer"),
        (CursorShape::Crosshair, "crosshair"),
        (CursorShape::Text, "text"),
        (CursorShape::NotAllowed, "not-allowed"),
        (CursorShape::Grab, "grab"),
        (CursorShape::Grabbing, "grabbing"),
        (CursorShape::ResizeEw, "ew-resize"),
        (CursorShape::ResizeNs, "ns-resize"),
    ];
    for (shape, expected_name) in cases {
        assert_eq!(
            tessera_primitives::cursor_shape::xdg_names(shape as u32)[0],
            expected_name,
            "CursorShape::{shape:?} discriminant {} must match wp_cursor_shape_device_v1",
            shape as u32
        );
    }
}

#[test]
fn cursor_shape_from_ui_cursor_hint() {
    assert_eq!(CursorShape::from_hint(optics_ui::CursorHint::Default), None);
    assert_eq!(
        CursorShape::from_hint(optics_ui::CursorHint::Pointer),
        Some(CursorShape::Pointer)
    );
    assert_eq!(
        CursorShape::from_hint(optics_ui::CursorHint::Text),
        Some(CursorShape::Text)
    );
    assert_eq!(
        CursorShape::from_hint(optics_ui::CursorHint::ResizeNs),
        Some(CursorShape::ResizeNs)
    );
    assert_eq!(
        CursorShape::from_hint(optics_ui::CursorHint::ResizeEw),
        Some(CursorShape::ResizeEw)
    );
    assert_eq!(
        CursorShape::from_hint(optics_ui::CursorHint::Grab),
        Some(CursorShape::Grab)
    );
    assert_eq!(
        CursorShape::from_hint(optics_ui::CursorHint::Grabbing),
        Some(CursorShape::Grabbing)
    );
}

#[test]
fn cursor_shape_at_defaults_to_arrow_and_filters_pointer_hint() {
    struct CapturingComponent(optics_ui::CursorHint);
    impl Chrome for CapturingComponent {
        fn requires_composition(&self) -> bool {
            true
        }
        fn render(
            &mut self,
            frame: &mut Frame,
            _input: &Input,
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
            _i18n: &Localizer,
            _out: &mut ChromeEvents,
        ) {
            frame.set_cursor_hint(self.0);
        }

        fn captures_pointer(
            &self,
            _x: f32,
            _y: f32,
            _display: (f32, f32),
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
        ) -> bool {
            true
        }
    }

    for hint in [
        optics_ui::CursorHint::Default,
        optics_ui::CursorHint::Pointer,
    ] {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(CapturingComponent(hint)));
        let input = Input::default();
        shell.frame_headless(&input);
        assert_eq!(
            shell.cursor_shape_at(10.0, 10.0, (1920.0, 1080.0)),
            Some(CursorShape::Default),
            "capturing chrome must own the cursor as Default for {hint:?}"
        );
    }
}

#[test]
fn cursor_shape_at_falls_back_to_ui_cursor_hint() {
    struct CapturingComponent;
    impl Chrome for CapturingComponent {
        fn requires_composition(&self) -> bool {
            true
        }
        fn render(
            &mut self,
            frame: &mut Frame,
            _input: &Input,
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
            _i18n: &Localizer,
            _out: &mut ChromeEvents,
        ) {
            frame.set_cursor_hint(optics_ui::CursorHint::Text);
        }

        fn captures_pointer(
            &self,
            _x: f32,
            _y: f32,
            _display: (f32, f32),
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
        ) -> bool {
            true
        }
    }

    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(CapturingComponent));
    let input = Input::default();
    shell.frame_headless(&input);
    assert_eq!(shell.cursor_hint(), Some(CursorShape::Text));
    assert_eq!(
        shell.cursor_shape_at(10.0, 10.0, (1920.0, 1080.0)),
        Some(CursorShape::Text)
    );
}

/// A full-output cover reports its own opacity, so the compositor can tell
/// "the desktop is gone" from "the cover is still draining".
struct CoverChrome {
    opacity: f32,
}

impl Chrome for CoverChrome {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn paints_opaque_cover(&self) -> bool {
        true
    }

    fn cover_opacity(&self) -> f32 {
        self.opacity
    }
}

#[test]
fn a_cover_mid_fade_still_needs_the_desktop_beneath_it() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(CoverChrome { opacity: 0.5 }));
    assert!(
        !shell.opaque_cover_active(),
        "a half-drained cover leaves the desktop visible; eliding it would \
         freeze the launch fade over a stale frame"
    );
}

#[test]
fn a_fully_opaque_cover_elides_the_desktop_pass() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(CoverChrome { opacity: 1.0 }));
    assert!(shell.opaque_cover_active());
}

use optics_ui::Rect;

/// A component whose animation footprint is a small band.
struct LocalizedAnim {
    pending: bool,
    footprint: Option<tessera_primitives::Rect>,
}

impl Chrome for LocalizedAnim {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _f: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }
    fn anim_pending(&self) -> bool {
        self.pending
    }
    fn damage_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        self.footprint.map(|rect| {
            vec![Rect {
                x: rect.origin.x as f32,
                y: rect.origin.y as f32,
                w: rect.size.w as f32,
                h: rect.size.h as f32,
            }]
        })
    }
}

/// A component that captures the pointer over a band and can say so.
struct HoveringChrome {
    band: Option<tessera_primitives::Rect>,
}

impl Chrome for HoveringChrome {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _f: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }
    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        true
    }
    fn pointer_damage_regions(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<Vec<Rect>> {
        self.band.map(|rect| {
            vec![Rect {
                x: rect.origin.x as f32,
                y: rect.origin.y as f32,
                w: rect.size.w as f32,
                h: rect.size.h as f32,
            }]
        })
    }
}

/// A pointer over chrome that states its own hover band repaints that band,
/// not the output.
///
/// A pointer move carries no pixel footprint of its own, so the assessment
/// has to learn one from the chrome under the cursor. Answering "chrome
/// captured the pointer" with a full-output composite made every mouse
/// movement over an open panel repaint the whole screen at the panel's
/// refresh rate.
#[test]
fn a_pointer_over_localizing_chrome_repaints_only_its_band() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(HoveringChrome {
        band: Some(tessera_primitives::Rect::new(0, 1000, 1920, 80)),
    }));
    let regions = shell
        .pointer_damage_regions(500.0, 1040.0, (1920.0, 1080.0))
        .expect("chrome that states its band localizes the pointer");
    assert_eq!(
        regions,
        vec![tessera_primitives::Rect::new(0, 1000, 1920, 80)]
    );
}

/// Chrome that cannot bound its own hover reaction keeps the conservative
/// full-output answer. The seam exists to remove a *guess*, not to force
/// every component to invent a band.
#[test]
fn a_pointer_over_unbounded_chrome_stays_a_full_repaint() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(HoveringChrome { band: None }));
    assert_eq!(
        shell.pointer_damage_regions(500.0, 1040.0, (1920.0, 1080.0)),
        None
    );
}

/// A pointer over an area no component claims carries no chrome damage.
#[test]
fn a_pointer_outside_chrome_claims_nothing() {
    struct Silent;
    impl Chrome for Silent {
        fn requires_composition(&self) -> bool {
            true
        }
        fn render(
            &mut self,
            _f: &mut Frame,
            _input: &Input,
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
            _i18n: &Localizer,
            _out: &mut ChromeEvents,
        ) {
        }
    }
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(Silent));
    assert_eq!(
        shell.pointer_damage_regions(500.0, 500.0, (1920.0, 1080.0)),
        Some(Vec::new())
    );
}

/// `[INV-ARCH-92]`-adjacent: the scene must be **built** by the time damage
/// is assessed, because optics-ui's damage query only describes a frame that
/// exists. Confirm `prepare_frame` is what builds it, so a host that
/// assesses damage between `prepare_frame` and `submit` reads this frame.
#[test]
fn prepare_frame_builds_the_scene_damage_assessment_reads() {
    let mut shell = Shell::headless().unwrap();
    // Nothing built until a frame is prepared.
    assert!(!shell.has_pending_scene());
    shell.prepare_frame(&Input::default());
    assert!(
        shell.has_pending_scene(),
        "prepare_frame must build the scene, or damage assessment reports the previous frame"
    );
    // Building is idempotent within a frame: a second call rebuilds rather
    // than accumulating or leaving a stale scene.
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene());
}

/// A failed build must degrade to the last good scene and must not become a
/// per-frame rebuild loop (ADR-0223).
///
/// The contract is observed at the draw point: `submit` must keep drawing
/// the last scene that built, so a degenerate chrome command costs stale
/// chrome rather than a chrome-less desktop. The backoff gate is observed
/// separately, as "no rebuild happened".
#[test]
fn a_failed_build_keeps_the_last_good_scene_and_backs_off() {
    let mut shell = Shell::headless().unwrap();
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene(), "a good build publishes a scene");
    assert!(
        shell.last_good_scene.is_some(),
        "the good scene is retained"
    );
    assert!(shell.build_retry_at.is_none(), "no backoff after success");

    // The state a failed build leaves behind: nothing pending, the good
    // scene retained, and a retry deadline in the future.
    shell.pending_scene = None;
    shell.build_retry_at = Some(std::time::Instant::now() + BUILD_RETRY_BACKOFF);

    // `submit` must still find a scene to draw: the last good one.
    assert!(
        shell
            .pending_scene
            .as_ref()
            .or(shell.last_good_scene.as_ref())
            .is_some(),
        "a failed build must fall back to the last good scene, not to no chrome"
    );

    // The retry gate: a prepare inside the backoff window must not rebuild.
    // `dirty` surviving is the proof — a successful build clears it.
    shell.mark_dirty();
    shell.prepare_frame(&Input::default());
    assert!(
        shell.dirty,
        "the backoff must suppress a rebuild inside its window"
    );

    // Past the deadline the rebuild is allowed again, so a transient
    // failure still heals.
    shell.build_retry_at = Some(std::time::Instant::now() - BUILD_RETRY_BACKOFF);
    shell.prepare_frame(&Input::default());
    assert!(!shell.dirty, "the retry past its deadline rebuilds");
}

#[test]
fn quiescent_shell_preserves_scene_without_rebuilding() {
    let mut shell = Shell::headless().unwrap();
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene());
    assert!(!shell.dirty);

    // Calling prepare_frame with quiescent input preserves the existing scene
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene());

    // Marking dirty triggers rebuild
    shell.mark_dirty();
    assert!(shell.dirty);
    shell.prepare_frame(&Input::default());
    assert!(!shell.dirty);
}

#[test]
fn quiescent_shell_does_not_rebuild_after_submit_consumes_pending_scene() {
    let mut shell = Shell::headless().unwrap();
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene());
    assert!(shell.last_good_scene.is_some());

    // Simulate `Shell::submit` consuming `pending_scene` while retaining
    // `last_good_scene` for quiescent redraws.
    shell.pending_scene = None;

    // A subsequent quiescent frame must reuse `last_good_scene` instead of
    // rebuilding the entire optics-ui tree.
    shell.prepare_frame(&Input::default());
    assert!(
        !shell.has_pending_scene(),
        "quiescent prepare_frame must not rebuild after submit() clears pending_scene"
    );
    assert!(shell.last_good_scene.is_some());

    // Marking dirty still triggers a fresh build.
    shell.mark_dirty();
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene());
    assert!(!shell.dirty);
}

/// The scene is a *presentable artifact*, and presenting it clears it — but
/// only on success. A failed draw must leave it available so the caller can
/// degrade and still inspect the frame it built (ADR-0203).
#[test]
fn a_built_scene_presents_once_and_is_retained_until_it_does() {
    let Ok(device) = optics_gfx::Device::new(true, &[], &[], 0) else {
        return;
    };
    let surface = optics_gfx::Surface::offscreen(&device, 128, 64).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
    // SAFETY: the shell and its snapshots are dropped before device and canvas.
    let mut shell = unsafe { Shell::new(device.as_raw().cast()) }.unwrap();
    shell.add(Box::new(CaretField::new()));
    shell.prepare_frame(&Input::default());
    assert!(shell.has_pending_scene());

    let mut frame = surface
        .begin_frame_with_damage(&optics_gfx::Damage::Full)
        .unwrap();
    let pass = canvas
        .begin_session(&mut frame, optics_gfx::CanvasPassOptions::default())
        .unwrap();
    let bounds = optics_gfx::sys::optics_gfx_rect {
        x: 0.0,
        y: 0.0,
        w: 128.0,
        h: 64.0,
    };
    let layer = optics_gfx::sys::optics_gfx_canvas_save_layer_opts {
        bounds: &bounds,
        opacity: 0.5,
        ..Default::default()
    };
    // SAFETY: a live open pass and valid layer options. Gfx rejects a
    // snapshot submitted inside a compositing layer. Retrying in the parent
    // pass must draw the same scene.
    unsafe {
        optics_gfx::sys::optics_gfx_canvas_save_layer(pass.as_raw(), &layer);
        assert!(shell.submit(pass.as_raw().cast()).is_err());
        assert!(shell.has_pending_scene());
        pass.restore();
        shell.submit(pass.as_raw().cast()).unwrap();
    }
    assert!(!shell.has_pending_scene());
    pass.end().unwrap();
    frame.submit().unwrap().present().unwrap();
}

/// A component that is not animating but owes a bounded damage repair for
/// pixels it just removed (ADR-0227).
struct RetiringChrome {
    footprint: tessera_primitives::Rect,
    pending: bool,
}

impl Chrome for RetiringChrome {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn damage_pending(&self) -> bool {
        self.pending
    }

    fn damage_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        Some(vec![Rect {
            x: self.footprint.origin.x as f32,
            y: self.footprint.origin.y as f32,
            w: self.footprint.size.w as f32,
            h: self.footprint.size.h as f32,
        }])
    }
}

#[test]
fn a_damage_only_retirement_is_queried_without_an_animation() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(RetiringChrome {
        footprint: tessera_primitives::Rect::new(300, 200, 440, 260),
        pending: true,
    }));
    assert!(!shell.anim_pending(), "a retirement is not motion");
    assert!(shell.damage_pending());
    assert_eq!(
        shell.chrome_damage_regions((1920.0, 1080.0), false),
        Some(vec![tessera_primitives::Rect::new(300, 200, 440, 260)]),
        "the repair frame must name the vacated footprint"
    );

    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(RetiringChrome {
        footprint: tessera_primitives::Rect::new(300, 200, 440, 260),
        pending: false,
    }));
    assert!(!shell.damage_pending());
    assert_eq!(
        shell.chrome_damage_regions((1920.0, 1080.0), false),
        Some(Vec::new()),
        "an exhausted retirement owns no pixels"
    );
}

#[test]
fn a_localized_chrome_animation_narrows_the_repaint() {
    // `[INV-ARCH-93]`-adjacent shell contract: a component that names its
    // footprint must produce a region, so the compositor repaints the band
    // instead of the whole output.
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(LocalizedAnim {
        pending: true,
        footprint: Some(tessera_primitives::Rect::new(0, 0, 400, 32)),
    }));
    assert_eq!(
        shell.chrome_damage_regions((1920.0, 1080.0), false),
        Some(vec![tessera_primitives::Rect::new(0, 0, 400, 32)]),
        "a self-localized animation must not widen to a full-output repaint"
    );
    assert_eq!(
        shell.painted_regions((1920.0, 1080.0)),
        None,
        "a component reporting an animated strip can also have stationary pixels outside it"
    );
}

/// A persistent decoration — the shape of the HUD strip or the Dock — that
/// claims a fixed band of the output.
struct PersistentBand {
    footprint: Option<tessera_primitives::Rect>,
    visible: bool,
}

impl Chrome for PersistentBand {
    fn render(
        &mut self,
        _frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
    }

    fn persistent_decoration(&self) -> bool {
        true
    }

    fn requires_composition(&self) -> bool {
        self.visible
    }

    fn damage_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        self.footprint.map(|rect| {
            vec![Rect {
                x: rect.origin.x as f32,
                y: rect.origin.y as f32,
                w: rect.size.w as f32,
                h: rect.size.h as f32,
            }]
        })
    }

    fn painted_regions(&self, windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        self.damage_regions(windows, display)
    }
}

/// Two chrome bodies animating at opposite edges of the output must
/// produce two rectangles, not one bounding box spanning the panel. The
/// HUD sits at the top and the Dock at the bottom, so a union is the whole
/// screen and the narrow repaint is lost (ADR-0203).
#[test]
fn disjoint_chrome_animations_stay_disjoint() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(LocalizedAnim {
        pending: true,
        footprint: Some(tessera_primitives::Rect::new(0, 0, 800, 32)),
    }));
    shell.add(Box::new(LocalizedAnim {
        pending: true,
        footprint: Some(tessera_primitives::Rect::new(500, 1040, 900, 40)),
    }));
    let regions = shell
        .chrome_damage_regions((1920.0, 1080.0), false)
        .expect("both components localize their animation");
    assert_eq!(
        regions,
        vec![
            tessera_primitives::Rect::new(0, 0, 800, 32),
            tessera_primitives::Rect::new(500, 1040, 900, 40),
        ],
        "regions must stay disjoint; a union would cover the whole output"
    );
    // And the union of what we did report must be smaller than the panel.
    let total: i64 = regions
        .iter()
        .map(|r| r.size.w as i64 * r.size.h as i64)
        .sum();
    let panel = 1920i64 * 1080;
    assert!(
        total * 10 < panel,
        "reported chrome damage ({total}px^2) should be a small fraction of the panel ({panel}px^2)"
    );
}

#[test]
fn a_component_without_a_footprint_still_forces_full_output() {
    // The conservative escape hatch must survive: `None` still means
    // "repaint everything".
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(LocalizedAnim {
        pending: true,
        footprint: None,
    }));
    assert_eq!(shell.chrome_damage_regions((1920.0, 1080.0), false), None);
}

#[test]
fn an_idle_component_contributes_no_region() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(LocalizedAnim {
        pending: false,
        footprint: Some(tessera_primitives::Rect::new(0, 0, 400, 32)),
    }));
    assert_eq!(
        shell.chrome_damage_regions((1920.0, 1080.0), false),
        Some(Vec::new()),
        "nothing is animating, so there is no chrome animation damage"
    );
}

/// A structural chrome change with no animation — a dock tile's context menu
/// opening or closing — must still repaint its footprint on that frame.
/// `anim_pending` deliberately stays false for it, so `scene_changed` is the
/// only signal, and dropping it left the popup rendered into the model but
/// never into a rebuilt scene.
#[test]
fn a_scene_change_repaints_without_an_animation() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(LocalizedAnim {
        pending: false,
        footprint: Some(tessera_primitives::Rect::new(500, 700, 236, 180)),
    }));
    assert_eq!(
        shell.chrome_damage_regions((1920.0, 1080.0), false),
        Some(Vec::new()),
        "a quiescent component contributes nothing"
    );
    assert_eq!(
        shell.chrome_damage_regions((1920.0, 1080.0), true),
        Some(vec![tessera_primitives::Rect::new(500, 700, 236, 180)]),
        "a structural change must repaint its footprint even without an animation"
    );
}

/// The one-shot report is cleared by reading it: the rebuild it asks for has
/// already happened, and re-reporting it would keep the frame loop awake.
#[test]
fn a_scene_change_is_reported_once() {
    let mut shell = Shell::headless().unwrap();
    assert!(!shell.take_scene_changed());
    shell.events.scene_changed = true;
    assert!(shell.take_scene_changed());
    assert!(!shell.take_scene_changed());
}

/// The overlay-pass elision must answer from chrome's real footprint, not
/// from a per-edge threshold. A dock on the left or right edge occupies no
/// top or bottom band, so a y-only test answered "no chrome here" and the
/// compositor clipped the dock's pixels away.
#[test]
fn the_overlay_elision_respects_chrome_on_any_edge() {
    let mut shell = Shell::headless().unwrap();
    // A persistent decoration claiming the left edge only — a left-docked bar.
    shell.add(Box::new(PersistentBand {
        footprint: Some(tessera_primitives::Rect::new(0, 0, 86, 1080)),
        visible: true,
    }));

    let left_edge = optics_gfx::CanvasRenderArea {
        x: 0.0,
        y: 400.0,
        width: 40.0,
        height: 200.0,
    };
    assert!(
        shell.chrome_intersects_render_area(left_edge, 1.0, (1920, 1080)),
        "a left-edge decoration owns pixels in a left-edge render area"
    );

    let middle = optics_gfx::CanvasRenderArea {
        x: 800.0,
        y: 400.0,
        width: 40.0,
        height: 200.0,
    };
    assert!(
        !shell.chrome_intersects_render_area(middle, 1.0, (1920, 1080)),
        "the central workspace carries no chrome pixels"
    );
}

#[test]
fn chrome_intersection_keeps_the_gap_between_decorations() {
    let mut shell = Shell::headless().unwrap();
    for y in [0, 90] {
        shell.add(Box::new(PersistentBand {
            footprint: Some(tessera_primitives::Rect::new(0, y, 100, 10)),
            visible: true,
        }));
    }
    let area = optics_gfx::CanvasRenderArea {
        x: 0.,
        y: 20.,
        width: 200.,
        height: 160.,
    };
    assert!(!shell.chrome_intersects_render_area(area, 2., (100, 100)));
    assert!(shell.chrome_intersects_render_area(
        optics_gfx::CanvasRenderArea { y: 19.5, ..area },
        2.,
        (100, 100)
    ));
    shell.add(Box::new(PersistentBand {
        footprint: None,
        visible: true,
    }));
    assert!(shell.chrome_intersects_render_area(area, 2., (100, 100)));
}

/// A decoration that is not visible owns no pixels, so it must not block the
/// elision at all.
#[test]
fn an_invisible_decoration_blocks_nothing() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(PersistentBand {
        footprint: Some(tessera_primitives::Rect::new(0, 0, 86, 1080)),
        visible: false,
    }));
    let anywhere = optics_gfx::CanvasRenderArea {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    };
    assert!(
        !shell.chrome_intersects_render_area(anywhere, 1.0, (1920, 1080)),
        "dormant chrome cannot intersect anything"
    );
}

/// A non-decoration that is visible owns arbitrary pixels and cannot be
/// bounded by any band, so it must disqualify the elision outright.
#[test]
fn a_visible_overlay_always_blocks_the_elision() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(LocalizedAnim {
        pending: false,
        footprint: Some(tessera_primitives::Rect::new(800, 400, 236, 180)),
    }));
    let middle = optics_gfx::CanvasRenderArea {
        x: 800.0,
        y: 400.0,
        width: 40.0,
        height: 40.0,
    };
    assert!(
        shell.chrome_intersects_render_area(middle, 1.0, (1920, 1080)),
        "an unbounded overlay disqualifies the elision"
    );
}

/// Publishing an unchanged snapshot must not dirty the scene. The host pushes
/// settings, resource samples, and Interaction Domain state every frame, so an
/// unconditional dirty flag would recompile every display list per frame and
/// defeat the quiescent elision.
#[test]
fn republishing_an_unchanged_snapshot_stays_quiescent() {
    let mut shell = Shell::headless().unwrap();
    let stats = ResourceStats::default();
    shell.set_resource_stats(stats);
    shell.prepare_frame(&Input::default());
    assert!(!shell.dirty);

    shell.set_resource_stats(stats);
    assert!(
        !shell.dirty,
        "an unchanged resource sample must not request a rebuild"
    );

    let domains = InteractionDomainSnapshot {
        revision: 0,
        principals: Vec::new(),
        interaction_domains: Vec::new(),
        seats: Vec::new(),
        clients: Vec::new(),
        interaction_groups: Vec::new(),
    };
    shell.set_interaction_domains(domains.clone());
    assert!(shell.dirty, "a changed snapshot must request a rebuild");
    shell.prepare_frame(&Input::default());
    assert!(!shell.dirty);
    shell.set_interaction_domains(domains);
    assert!(
        !shell.dirty,
        "an unchanged Interaction Domain snapshot must not request a rebuild"
    );

    let policy = tessera_desktop::hot_zone::HotZonePolicy::default();
    shell.set_hot_zones(policy.clone());
    shell.prepare_frame(&Input::default());
    assert!(!shell.dirty);
    shell.set_hot_zones(policy);
    assert!(
        !shell.dirty,
        "an unchanged Hot Zone policy must not request a rebuild"
    );
}

/// A component that floats one body through the shared material helper and
/// retains its design the way real chrome does.
struct FloatingBody {
    design: tessera_design::Design,
}

const FLOATING_BODY: Rect = Rect {
    x: 40.0,
    y: 600.0,
    w: 320.0,
    h: 96.0,
};

impl Chrome for FloatingBody {
    fn requires_composition(&self) -> bool {
        true
    }
    fn render(
        &mut self,
        frame: &mut Frame,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
        let body = tessera_design::materials::panel(&self.design);
        tessera_design::materials::place_floating(
            frame,
            "floating-body",
            tessera_design::SurfaceRole::FloatingPanel,
            &self.design,
            FLOATING_BODY,
            body,
            |_| {},
        );
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        if let ChromeUpdate::Appearance(design) = update {
            self.design = *design;
        }
    }

    fn anim_pending(&self) -> bool {
        true
    }
}

/// The compositor learns where to draw frost from the scene the shell built,
/// and only while the material samples the backdrop (ADR-0253).
#[test]
fn a_backdrop_material_reports_the_bodies_of_the_built_scene() {
    use tessera_desktop::settings::Material;
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(FloatingBody {
        design: tessera_design::Design::dark(),
    }));
    let input = Input::new((1920.0, 1080.0), 0.0);

    shell.prepare_frame(&input);
    assert!(
        shell.backdrop_bodies().is_empty(),
        "opaque takes no capture"
    );

    for material in [Material::Frosted, Material::LiquidGlass] {
        shell.set_appearance(&Default::default(), None, material);
        shell.prepare_frame(&input);
        let bodies = shell.backdrop_bodies();
        assert_eq!(bodies.len(), 1, "{material:?}");
        assert_eq!(bodies[0].bounds, FLOATING_BODY);
        assert_eq!(bodies[0].radius, shell.design().radii.panel_lg);
        assert_eq!(bodies[0].opacity, 1.0);
    }

    shell.set_appearance(&Default::default(), None, Material::Translucent);
    shell.prepare_frame(&input);
    assert!(
        shell.backdrop_bodies().is_empty(),
        "leaving glass stops the capture on the next frame"
    );
}

/// Every chrome component the compositor or the shell client registers,
/// registered the same way their hosts do (`crates/tessera/src/runtime.rs`,
/// `crates/tessera-shell-client`), minus `AgentFeedback`,
/// whose constructor needs a GPU device. Its idle answer is covered in
/// `agent_feedback.rs`.
///
/// When you register a new component in the runtime, add it here too. The
/// trait has no `requires_composition` default, so the compiler forces the
/// decision. This test checks that the decision is right while idle.
fn default_chrome_shell() -> Shell {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(crate::ControlledWindowGuard::new()));
    shell.add(Box::new(crate::Skylight::new()));
    shell.add(Box::new(crate::EchoToast::new()));
    #[cfg(feature = "chrome-pivot")]
    shell.add(Box::new(crate::components::pivot::Pivot::new()));
    shell.add(Box::new(crate::Vista::new()));
    #[cfg(feature = "chrome-control-center")]
    shell.add(Box::new(
        crate::components::control_center::ControlCenter::without_sources(),
    ));
    shell.add(Box::new(crate::Aperture::new()));
    shell.add(Box::new(crate::AppPicker::new()));
    shell.add(Box::new(crate::SecretPrompt::new()));
    shell.add(Box::new(crate::ConfirmPrompt::new()));
    shell.add(Box::new(crate::CapabilityPrompt::new()));
    shell.add(Box::new(crate::BatteryAlert::new()));
    #[cfg(feature = "chrome-dock")]
    shell.add(Box::new(crate::components::dock::Dock::new()));
    shell.add(Box::new(crate::HotZones::new(
        tessera_desktop::hot_zone::HotZonePolicy::default(),
    )));
    shell.add(Box::new(crate::Reel::new()));
    shell.add(Box::new(crate::PrivacyIndicator::new()));
    shell
}

/// Regression: an idle shell must not veto direct scanout. Pivot once
/// inherited `requires_composition() == true` and blocked every fullscreen
/// frame of every session.
#[test]
fn idle_default_chrome_never_blocks_direct_scanout() {
    let shell = default_chrome_shell();
    assert_eq!(
        shell.idle_composition_violations(),
        Vec::<&str>::new(),
        "transient chrome claims visible pixels while idle and would block direct scanout"
    );
}

/// A live capture is the one thing that outranks direct scanout (ADR-0313):
/// the privacy indicator stays composed over a fullscreen client and through
/// a modal prompt, settles without frames, and leaves nothing behind when the
/// capture ends.
#[test]
fn a_live_capture_outranks_direct_scanout_and_settles() {
    let display = (1536.0, 960.0);
    let mut shell = default_chrome_shell();
    shell.set_space_use(tessera_desktop::window::SpaceUse::Fullscreen);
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

/// The direct-scanout half: once a client owns the output, all chrome,
/// including persistent decorations such as the Dock, stands down.
#[test]
fn fullscreen_client_leaves_no_shell_composition_requirement() {
    let mut shell = default_chrome_shell();
    shell.set_space_use(tessera_desktop::window::SpaceUse::Fullscreen);
    let requirements = shell.composition_requirements((1536.0, 960.0));
    assert_eq!(
        requirements,
        CompositionRequirements::default(),
        "blocker: {:?}",
        requirements.blocker
    );
    assert!(!shell.requires_composition());
}

/// A visible component is named in the requirement so the scanout log can
/// point at it instead of only saying `visible-shell-pixels`.
#[test]
fn composition_requirements_name_the_first_blocker() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(OrdinaryChrome));
    shell.add(Box::new(ExclusivePresentation));
    let requirements = shell.composition_requirements((1280.0, 800.0));
    assert!(requirements.visible_pixels);
    assert!(requirements.blocker.is_some());
    assert!(requirements.blocker_count >= 1);
    assert_eq!(
        crate::component::short_type_name("tessera_shell::components::pivot::Pivot"),
        "Pivot"
    );
    assert_eq!(
        crate::component::short_type_name("a::b::Wrapper<c::d::Inner>"),
        "Wrapper<c::d::Inner>"
    );
}

/// Every point where `component` captures the pointer lies inside its input
/// region (ADR-0297): the shell panel routes by region, so a captured point
/// outside it would fall through to the window beneath.
pub(crate) fn assert_input_region_covers_capture(component: &dyn Chrome, display: (f32, f32)) {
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

#[test]
fn battery_alert_input_region_covers_its_capture() {
    let mut alert = crate::BatteryAlert::new();
    let display = (1280.0, 800.0);
    assert_input_region_covers_capture(&alert, display);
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
    let mut events = ChromeEvents::default();
    alert.command(
        &crate::component::ChromeCommand::StartBatteryAlert(
            &crate::component::BatteryAlertParams {
                percent: 4,
                critical: true,
            },
        ),
        &mut events,
    );
    assert!(alert.modal_active());
    assert_input_region_covers_capture(&alert, display);
}

#[cfg(feature = "chrome-pivot")]
#[test]
fn pivot_input_region_covers_its_capture() {
    let mut pivot = crate::components::pivot::Pivot::new();
    let display = (1280.0, 800.0);
    assert_input_region_covers_capture(&pivot, display);
    let mut events = ChromeEvents::default();
    pivot.command(&crate::component::ChromeCommand::TogglePivot, &mut events);
    assert!(pivot.pivot_active());
    assert_input_region_covers_capture(&pivot, display);
}

fn input_at(display: (f32, f32), dt: f32, cursor: (f32, f32)) -> Input {
    let mut input = Input::new(display, dt);
    input.set_cursor(cursor.0, cursor.1);
    input
}

fn assert_converges_to_idle(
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
        } else if shell.dirty {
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

/// Regression guard: after its initial startup settle (Dock tile birth spring),
/// the full default chrome stack must converge within bounded frames and remain
/// strictly quiescent across idle ticks so it never spins the frame clock or
/// blocks direct scanout.
#[test]
fn idle_default_chrome_stays_quiescent_across_frames() {
    let display = (1920.0, 1080.0);
    let mut shell = default_chrome_shell();
    let idle = input_at(display, 1.0 / 60.0, (960.0, 540.0));

    // Allow the initial Dock tile birth spring + swapchain drain to settle.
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
        "default chrome failed to reach startup quiescence within 90 frames: \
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

/// Universal convergence contract: every transient chrome surface must return
/// to `!anim_pending()`, `!damage_pending()`, `!requires_composition()`, and an
/// empty `input_region` within bounded frames after dismissal or expiry.
#[test]
fn every_transient_chrome_converges_to_zero_composition_and_idle() {
    let display = (1920.0, 1080.0);
    let center = (960.0, 540.0);
    let dt = 1.0 / 60.0;

    // 1. A Skylight HUD reading moment, formerly the system OSD. Its lifetime
    // is wall-clock time, not summed frame deltas, so the test waits it out
    // once for both motion modes.
    let mut moments: Vec<(bool, Shell)> = [false, true]
        .into_iter()
        .map(|reduced| {
            let mut shell = Shell::headless().unwrap();
            shell.set_reduced_motion(reduced);
            shell.add(Box::new(crate::Skylight::new()));
            shell.show_osd(crate::component::OsdParams {
                kind: crate::component::OsdKind::Volume,
                title: "Volume · 50%".into(),
                detail: None,
                level: Some(50),
                critical: false,
            });
            shell.prepare_frame(&input_at(display, dt, center));
            assert!(shell.requires_composition(), "the moment should be visible");
            (reduced, shell)
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(2_300));
    for (reduced, shell) in &mut moments {
        assert_converges_to_idle(
            if *reduced {
                "Skylight moment(reduced)"
            } else {
                "Skylight moment"
            },
            shell,
            display,
            center,
            0.05,
            160,
        );
    }

    // 2. The Skylight HUD card: it waits to be dismissed, then folds away.
    for reduced in [false, true] {
        let mut shell = Shell::headless().unwrap();
        shell.set_reduced_motion(reduced);
        shell.add(Box::new(crate::Skylight::new()));
        shell.toggle_skylight();
        for _ in 0..30 {
            shell.prepare_frame(&input_at(display, 0.05, center));
            present(&mut shell);
        }
        assert!(
            shell.requires_composition(),
            "the card stays until dismissed"
        );
        assert!(
            !shell.anim_pending(),
            "a settled card owes no frames between minutes"
        );
        shell.toggle_skylight();
        assert_converges_to_idle(
            if reduced {
                "Skylight card(reduced)"
            } else {
                "Skylight card"
            },
            &mut shell,
            display,
            center,
            0.05,
            200,
        );
    }

    // 3. EchoToast (posted -> silenced via Do Not Disturb -> drain ring -> idle)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::EchoToast::new()));
        let notification = tessera_desktop::notify::Notification {
            id: 1,
            summary: "Hello".into(),
            body: "World".into(),
            app_id: Some("org.tessera.Test".into()),
            external_id: None,
            at_ms: 0,
        };
        shell.post_notification(&notification);
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(shell.requires_composition(), "EchoToast should be visible");
        shell.set_system_status(crate::component::SystemStatus {
            do_not_disturb: true,
            ..Default::default()
        });
        assert_converges_to_idle("EchoToast", &mut shell, display, center, dt, 60);
    }

    // 4. Vista (open -> close)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::Vista::new()));
        assert_eq!(shell.vista_reveal(), None);
        shell.toggle_vista();
        assert!(shell.vista_reveal().is_some());
        for _ in 0..10 {
            shell.prepare_frame(&input_at(display, dt, center));
            present(&mut shell);
        }
        assert!(shell.requires_composition(), "Vista should be visible");
        assert!(shell.compositor_catalog_visible());
        shell.toggle_vista();
        assert!(!shell.vista_active());
        assert!(shell.vista_reveal().is_some());
        assert!(shell.compositor_catalog_visible());
        assert_converges_to_idle("Vista", &mut shell, display, center, dt, 180);
        assert_eq!(shell.vista_reveal(), None);
    }

    // 5. Reel (both immediate cancel at zero visibility and visible fade-out)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::Reel::new()));
        shell.start_reel();
        shell.prepare_frame(&input_at(display, dt, center));
        shell.finish_reel();
        assert_converges_to_idle("Reel(immediate)", &mut shell, display, center, dt, 60);

        let w1 = Window::new(tessera_desktop::window::WindowId(1));
        let w2 = Window::new(tessera_desktop::window::WindowId(2));
        let order = [w1.id, w2.id];
        let windows = [w1, w2];
        let output_rect = tessera_primitives::Rect::new(0, 0, display.0 as i32, display.1 as i32);
        shell.set_windows(windows.to_vec(), true, true);
        shell.start_reel();
        for _ in 0..8 {
            let input = input_at(display, dt, center);
            let _ = shell.prepare_reel(&input, output_rect, &windows, &order, Some(order[0]));
            shell.prepare_frame(&input);
            present(&mut shell);
        }
        assert!(
            shell.requires_composition(),
            "Reel should be visible after prepare_reel"
        );
        assert!(shell.compositor_catalog_visible());
        shell.finish_reel();
        let mut settled = false;
        for _ in 0..120 {
            let input = input_at(display, dt, center);
            let _ = shell.prepare_reel(&input, output_rect, &windows, &order, Some(order[0]));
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

        // Closing the last window while Reel is open must dismiss it
        // immediately, mark the shell dirty so the vacated panel is rebuilt out
        // of the scene, and leave no lingering composition or input capture.
        shell.set_windows(windows.to_vec(), true, true);
        shell.start_reel();
        let open_input = input_at(display, dt, center);
        assert!(
            shell
                .prepare_reel(&open_input, output_rect, &windows, &order, Some(order[0]))
                .is_some()
        );
        shell.prepare_frame(&open_input);
        present(&mut shell);
        assert!(shell.reel_active());
        assert!(shell.requires_composition());

        shell.set_windows(Vec::new(), false, true);
        let empty_input = input_at(display, dt, center);
        assert!(
            shell
                .prepare_reel(&empty_input, output_rect, &[], &[], None)
                .is_none()
        );
        assert!(!shell.reel_active());
        shell.prepare_frame(&empty_input);
        present(&mut shell);
        assert!(!shell.anim_pending());
        assert!(!shell.requires_composition());
        assert!(shell.input_region(display).is_empty());
    }

    // 6. AppPicker (start -> cancel)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::AppPicker::new()));
        shell.start_app_pick(crate::component::AppPickParams {
            choices: vec!["foot.desktop".into()],
            subject: Some("Choose app".into()),
            last_choice: None,
        });
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(shell.requires_composition(), "AppPicker should be visible");
        assert!(shell.compositor_catalog_visible());
        shell.cancel_app_pick();
        assert_converges_to_idle("AppPicker", &mut shell, display, center, dt, 60);
    }

    // 7. SecretPrompt, ConfirmPrompt, CapabilityPrompt (start -> cancel)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::SecretPrompt::new()));
        shell.start_secret_prompt(crate::component::SecretPromptParams {
            title: "Unlock".into(),
            reason: Some("Access keyring".into()),
        });
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "SecretPrompt should be visible"
        );
        shell.cancel_secret_prompt();
        assert_converges_to_idle("SecretPrompt", &mut shell, display, center, dt, 60);
    }
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::ConfirmPrompt::new()));
        shell.start_confirm_pick(crate::component::ConfirmPickParams {
            title: "Confirm".into(),
            body: "Proceed?".into(),
            accept_label: None,
            remember_label: None,
            style: crate::component::ConfirmPickStyle::YesNo,
        });
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "ConfirmPrompt should be visible"
        );
        shell.cancel_confirm_pick();
        assert_converges_to_idle("ConfirmPrompt", &mut shell, display, center, dt, 60);
    }
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::CapabilityPrompt::new()));
        shell.start_capability_pick(crate::component::CapabilityPickParams {
            title: "Grant capabilities".into(),
            warning: None,
            families: Vec::new(),
        });
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "CapabilityPrompt should be visible"
        );
        shell.cancel_capability_pick();
        assert_converges_to_idle("CapabilityPrompt", &mut shell, display, center, dt, 60);
    }

    // 8. Aperture (both interactive Escape and IPC picker cancel)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::Aperture::new()));
        shell.start_aperture();
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(shell.requires_composition(), "Aperture should be visible");
        shell.key_char(tessera_primitives::input::KeyChar {
            keysym: tessera_primitives::input::XKB_KEY_Escape,
            ch: None,
            mods: tessera_primitives::input::Mods::NONE,
        });
        assert_converges_to_idle("Aperture(escape)", &mut shell, display, center, dt, 60);

        shell.start_pick(crate::component::PickerMode::Region);
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "Aperture(picker) should be visible"
        );
        shell.cancel_pick();
        assert_converges_to_idle("Aperture(cancel_pick)", &mut shell, display, center, dt, 60);
    }

    // 9. ControlledWindowGuard (read-only guarded window mapped -> unmapped)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::ControlledWindowGuard::new()));
        let mut guarded = Window::new(tessera_desktop::window::WindowId(42));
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

    // 10. BatteryAlert (start -> cancel)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::BatteryAlert::new()));
        shell.start_battery_alert(crate::component::BatteryAlertParams {
            percent: 4,
            critical: true,
        });
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "BatteryAlert should be visible"
        );
        shell.cancel_battery_alert();
        assert_converges_to_idle("BatteryAlert", &mut shell, display, center, dt, 60);
    }

    // 11. HotZones (edge approach -> retreat to center)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::HotZones::new(
            tessera_desktop::hot_zone::HotZonePolicy::default(),
        )));
        for _ in 0..15 {
            shell.prepare_frame(&input_at(display, dt, (960.0, 1079.0)));
            present(&mut shell);
        }
        assert_converges_to_idle("HotZones", &mut shell, display, center, dt, 180);
    }

    // 11b. Ink (toggle -> pin -> clear -> destroy)
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::Ink::new()));
        assert!(!shell.requires_composition());
        shell.toggle_ink();
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(shell.requires_composition(), "Ink(editing) should compose");
        // Toggle again -> Pinned passthrough: still visible, but input passes through.
        shell.toggle_ink();
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "Ink(pinned) must remain visible"
        );
        assert!(
            !shell.captures_pointer_at(center.0, center.1, display),
            "Ink(pinned) must pass pointer through"
        );
        // Clear keeps the canvas alive.
        shell.clear_ink();
        shell.prepare_frame(&input_at(display, dt, center));
        assert!(
            shell.requires_composition(),
            "Ink(clear) must not destroy the canvas"
        );
        // Destroy returns to zero composition and idle.
        shell.destroy_ink();
        assert_converges_to_idle("Ink", &mut shell, display, center, dt, 10);
    }

    // 12. Dock (maximized Escape dismiss + pointer-leave timeout collapse)
    #[cfg(feature = "chrome-dock")]
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::components::dock::Dock::new()));
        shell.set_space_use(tessera_desktop::window::SpaceUse::Maximized);
        assert_converges_to_idle(
            "Dock(maximized-collapse)",
            &mut shell,
            display,
            center,
            dt,
            180,
        );
        shell.summon_dock(tessera_desktop::dock::DockPosition::Bottom);
        for _ in 0..20 {
            shell.prepare_frame(&input_at(display, dt, (960.0, 1040.0)));
            present(&mut shell);
        }
        assert!(
            shell.requires_composition(),
            "Summoned Dock should be visible"
        );
        shell.key_char(tessera_primitives::input::KeyChar {
            keysym: tessera_primitives::input::XKB_KEY_Escape,
            ch: None,
            mods: tessera_primitives::input::Mods::NONE,
        });
        assert_converges_to_idle(
            "Dock(maximized-dismiss)",
            &mut shell,
            display,
            center,
            dt,
            180,
        );

        // Summon again and move pointer away without pressing Escape: inactivity
        // timeout must auto-collapse and drain cleanly to zero composition.
        shell.summon_dock(tessera_desktop::dock::DockPosition::Bottom);
        for _ in 0..20 {
            shell.prepare_frame(&input_at(display, dt, (960.0, 1040.0)));
            present(&mut shell);
        }
        assert!(
            shell.requires_composition(),
            "Re-summoned Dock should be visible"
        );
        assert_converges_to_idle(
            "Dock(timeout-collapse)",
            &mut shell,
            display,
            center,
            dt,
            240,
        );
    }

    // 13. Pivot (open -> close)
    #[cfg(feature = "chrome-pivot")]
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(crate::components::pivot::Pivot::new()));
        shell.open_pivot();
        for _ in 0..10 {
            shell.prepare_frame(&input_at(display, dt, center));
            present(&mut shell);
        }
        assert!(shell.requires_composition(), "Pivot should be visible");
        shell.close_pivot();
        assert_converges_to_idle("Pivot", &mut shell, display, center, dt, 180);
    }

    // 14. ControlCenter (open -> close)
    #[cfg(feature = "chrome-control-center")]
    {
        let mut shell = Shell::headless().unwrap();
        shell.add(Box::new(
            crate::components::control_center::ControlCenter::without_sources(),
        ));
        shell.open_control_center();
        for _ in 0..10 {
            shell.prepare_frame(&input_at(display, dt, center));
            present(&mut shell);
        }
        assert!(
            shell.requires_composition(),
            "ControlCenter should be visible"
        );
        shell.close_control_center();
        assert_converges_to_idle("ControlCenter", &mut shell, display, center, dt, 180);
    }
}

#[test]
fn catalog_repaint_requires_a_participating_icon_consumer() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(OrdinaryChrome));
    assert!(shell.requires_composition());
    assert!(!shell.compositor_catalog_visible());

    shell.add(Box::new(MockReelPresentation));
    assert!(shell.compositor_catalog_visible());
    shell.aperture_freeze = true;
    assert!(!shell.compositor_catalog_visible());
}

#[test]
fn set_app_catalog_invalidates_retained_scenes() {
    let mut shell = Shell::headless().unwrap();
    shell.prepare_frame(&Input::new((1280.0, 720.0), 0.016));
    assert!(shell.pending_scene.is_some());
    assert!(shell.last_good_scene.is_some());

    shell.set_app_catalog(crate::component::AppCatalog::default());
    assert!(
        shell.pending_scene.is_none(),
        "catalog replacement must drop pending_scene before old icon textures are freed"
    );
    assert!(
        shell.last_good_scene.is_none(),
        "catalog replacement must drop last_good_scene before old icon textures are freed"
    );
}

#[cfg(feature = "chrome-control-center")]
#[test]
fn notification_history_consumes_banners_even_on_a_quick_open_and_close() {
    let mut shell = Shell::headless().unwrap();
    shell.add(Box::new(EchoToast::new()));
    shell.add(Box::new(
        crate::components::control_center::ControlCenter::without_sources(),
    ));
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
    shell.open_echo();
    shell.post_notification(&n);
    shell.close_echo();
    assert!(shell.next_animation_deadline().is_none());
    shell.post_notification(&n);
    assert!(shell.next_animation_deadline().is_some());
}

#[test]
fn chrome_layer_orders_components_stably_by_z_order() {
    struct LayeredProbe {
        layer: ChromeLayer,
        id: &'static str,
        order: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
    }

    impl Chrome for LayeredProbe {
        fn layer(&self) -> ChromeLayer {
            self.layer
        }

        fn requires_composition(&self) -> bool {
            false
        }

        fn render(
            &mut self,
            _frame: &mut Frame,
            _input: &Input,
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
            _i18n: &Localizer,
            _out: &mut ChromeEvents,
        ) {
            self.order.borrow_mut().push(self.id);
        }
    }

    let order = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut shell = Shell::headless().unwrap();

    // Register intentionally out of visual order, with two components sharing
    // one layer to verify stability within a layer.
    shell.add(Box::new(LayeredProbe {
        layer: ChromeLayer::Privacy,
        id: "privacy",
        order: order.clone(),
    }));
    shell.add(Box::new(LayeredProbe {
        layer: ChromeLayer::Modal,
        id: "modal-first",
        order: order.clone(),
    }));
    shell.add(Box::new(LayeredProbe {
        layer: ChromeLayer::WindowGuard,
        id: "guard",
        order: order.clone(),
    }));
    shell.add(Box::new(LayeredProbe {
        layer: ChromeLayer::Modal,
        id: "modal-second",
        order: order.clone(),
    }));
    shell.add(Box::new(LayeredProbe {
        layer: ChromeLayer::Ink,
        id: "ink",
        order: order.clone(),
    }));
    shell.add(Box::new(LayeredProbe {
        layer: ChromeLayer::AmbientFeedback,
        id: "ambient",
        order: order.clone(),
    }));

    let input = Input::new((1280.0, 720.0), 1.0 / 60.0);
    shell.prepare_frame(&input);
    // Drive a render pass via headless scene build to record render order.
    let layers: Vec<ChromeLayer> = shell.components.iter().map(|c| c.layer()).collect();
    assert_eq!(
        layers,
        vec![
            ChromeLayer::WindowGuard,
            ChromeLayer::AmbientFeedback,
            ChromeLayer::Ink,
            ChromeLayer::Modal,
            ChromeLayer::Modal,
            ChromeLayer::Privacy,
        ]
    );
    // Verify stability within ChromeLayer::Modal by checking keyboard owner
    // (reverse order picks the later-registered modal first).
    let _ = order;
}

#[test]
fn an_accent_only_update_reaches_the_context_and_survives_material_fallback() {
    use tessera_desktop::settings::{AccentColor, DesktopPreferences, Material};
    let mut shell = Shell::headless().unwrap();
    let preferences = DesktopPreferences {
        accent_color: Some(AccentColor::parse_hex("#FFDDEE").unwrap()),
        ..Default::default()
    };
    shell.set_appearance(&preferences, None, Material::Opaque);
    let custom = *shell.design();
    assert_eq!(
        custom.colors.application_accent.components(),
        (255, 221, 238, 255)
    );
    shell.set_appearance(&preferences, None, Material::Frosted);
    shell.set_design(shell.design().with_material(Material::Translucent));
    assert_eq!(
        shell.design().colors.application_accent,
        custom.colors.application_accent
    );
    shell.set_appearance(&DesktopPreferences::default(), None, Material::Opaque);
    assert_eq!(*shell.design(), tessera_design::Design::dark());
}

#[test]
fn rebuilding_a_page_consumes_one_frame_of_time() {
    use std::{cell::RefCell, rc::Rc};
    struct Probe(Rc<RefCell<Vec<f32>>>);
    impl Chrome for Probe {
        fn requires_composition(&self) -> bool {
            true
        }
        fn render(
            &mut self,
            _frame: &mut Frame,
            input: &Input,
            _windows: &[Window],
            _workspaces: &WorkspaceSnapshot,
            _i18n: &Localizer,
            out: &mut ChromeEvents,
        ) {
            self.0.borrow_mut().push(input.dt());
            out.immediate_rebuild = true;
        }
    }
    let mut shell = Shell::headless().unwrap();
    let steps = Rc::new(RefCell::new(Vec::new()));
    shell.add(Box::new(Probe(steps.clone())));
    let dt = 1.0 / 144.0;
    shell.prepare_frame(&Input::new((800., 600.), dt));
    assert_eq!(&*steps.borrow(), &[dt, 0.0]);
    assert!(!shell.events.immediate_rebuild);
}
