use super::*;

mod occlusion;
mod perf_suite;
mod placement;

/// Shared offscreen composition target used by both pixel-equivalence tests
/// (`occlusion`) and the layered benchmark suite (`perf_suite`).
pub(super) struct OffscreenTarget {
    renderer: Renderer,
    canvas: optics_gfx::Canvas,
    surface: optics_gfx::Surface,
    size: (u32, u32),
}

impl OffscreenTarget {
    pub(super) fn new(
        device: &optics_gfx::Device,
        size: (u32, u32),
        scale: f32,
        readback: bool,
    ) -> Self {
        let surface = if readback {
            optics_gfx::Surface::offscreen_readback(device, size.0, size.1)
        } else {
            optics_gfx::Surface::offscreen(device, size.0, size.1)
        }
        .unwrap();
        let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
        canvas.set_scale(scale);
        Self {
            renderer: Renderer::new(),
            canvas,
            surface,
            size,
        }
    }

    pub(super) fn draw_ordered(
        &mut self,
        device: &optics_gfx::Device,
        order: &[usize],
        frames: &[SurfacePixels<'_>],
        damage: &crate::presentation::FrameDamage,
    ) -> crate::presentation::FrameDamage {
        use crate::presentation::{FrameDamage, frame_damage_scope};

        self.renderer.begin_frame();
        let mut frame = self
            .surface
            .begin_frame_with_damage(&damage.to_gfx_damage())
            .unwrap();
        let repaint = FrameDamage::from_gfx_damage(frame.repaint_scope().unwrap());
        let session = self
            .canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(0xff00_0000),
                    damage: frame_damage_scope(&repaint, self.size),
                },
            )
            .unwrap();
        self.renderer
            .draw_surfaces_ordered(device, &session, order, frames, &[]);
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
        repaint
    }

    pub(super) fn pixels(&self) -> Vec<u8> {
        let mut pixels = vec![0; (self.size.0 * self.size.1 * 4) as usize];
        self.surface.read_pixels(&mut pixels).unwrap();
        pixels
    }
}

fn painted(
    source: OrderedSurfaceSource,
    window: Option<tessera_desktop::window::WindowId>,
    feedback: bool,
) -> OrderedWindowSurface {
    OrderedWindowSurface {
        source,
        window,
        feedback,
        paint: true,
    }
}

fn shadow_only(
    source: OrderedSurfaceSource,
    window: tessera_desktop::window::WindowId,
) -> OrderedWindowSurface {
    OrderedWindowSurface {
        source,
        window: Some(window),
        feedback: false,
        paint: false,
    }
}

#[test]
fn window_feedback_follows_complete_mixed_backing_tree_before_modal() {
    use OrderedSurfaceSource::{Dmabuf, Shm};
    use tessera_desktop::window::WindowId;
    // Below-parent subsurface, parent, above-parent subsurface, popup,
    // then a modal dialog and a nested modal, each with its own tree.
    let sources = ordered_surface_sources(
        &[10, 11, 12, 13, 20, 21, 30],
        &[10, 12, 20, 30],
        &[11, 13, 21],
    );
    let surfaces = ordered_window_surfaces(
        sources,
        |source| {
            Some(WindowId(match source {
                Shm(0 | 1) | Dmabuf(0 | 1) => 1,
                Shm(2) | Dmabuf(2) => 2,
                Shm(3) => 3,
                _ => unreachable!(),
            }))
        },
        None,
        None,
    );
    assert_eq!(
        surfaces,
        vec![
            painted(Shm(0), Some(WindowId(1)), false),
            painted(Dmabuf(0), Some(WindowId(1)), false),
            painted(Shm(1), Some(WindowId(1)), false),
            painted(Dmabuf(1), Some(WindowId(1)), true),
            painted(Shm(2), Some(WindowId(2)), false),
            painted(Dmabuf(2), Some(WindowId(2)), true),
            painted(Shm(3), Some(WindowId(3)), true),
        ]
    );
}

#[test]
fn preview_trees_preserve_mixed_order_and_omit_unowned_or_unlisted_surfaces() {
    use OrderedSurfaceSource::{Dmabuf, Shm};
    use tessera_primitives::WindowId;
    let sources = ordered_surface_sources(&[11, 12, 20, 13, 30, 11], &[12, 20, 30, 40], &[11, 13]);
    let trees = preview_trees(sources, |s| match s {
        Shm(2) => None,
        Shm(1) => Some(WindowId(2)),
        _ => Some(WindowId(1)),
    });
    assert_eq!(trees.len(), 2);
    assert_eq!(trees[&WindowId(1)], [Dmabuf(0), Shm(0), Dmabuf(1)]);
    assert_eq!(trees[&WindowId(2)], [Shm(1)]);
}

#[test]
fn workspace_feedback_excludes_filtered_and_unordered_windows() {
    use OrderedSurfaceSource::Shm;
    use tessera_desktop::window::WindowId;
    let sources = ordered_surface_sources(&[10, 20, 21], &[10, 20, 21, 30], &[]);
    let filter = HashSet::from([WindowId(2), WindowId(3)]);
    let surfaces = ordered_window_surfaces(
        sources,
        |source| {
            Some(WindowId(match source {
                Shm(0) => 1,
                Shm(1 | 2) => 2,
                Shm(3) => 3,
                _ => unreachable!(),
            }))
        },
        Some(&filter),
        None,
    );
    assert_eq!(
        surfaces,
        vec![
            painted(Shm(1), Some(WindowId(2)), false),
            painted(Shm(2), Some(WindowId(2)), true),
        ]
    );
}

#[test]
fn promoted_child_keeps_parent_pixels_and_feedback_on_primary() {
    use OrderedSurfaceSource::Shm;
    use tessera_desktop::window::WindowId;
    let sources = ordered_surface_sources(&[10, 20, 21], &[10, 20, 21], &[]);
    let surfaces = ordered_window_surfaces(
        sources,
        |source| {
            Some(WindowId(match source {
                Shm(0) => 1,
                Shm(1 | 2) => 2,
                _ => unreachable!(),
            }))
        },
        None,
        Some(Shm(2)),
    );
    assert_eq!(
        surfaces,
        vec![
            painted(Shm(0), Some(WindowId(1)), true),
            painted(Shm(1), Some(WindowId(2)), true),
            shadow_only(Shm(2), WindowId(2)),
        ]
    );
}

#[test]
fn excluded_overlay_window_keeps_its_shadow_anchor_in_z_order() {
    use OrderedSurfaceSource::Shm;
    use tessera_desktop::window::WindowId;
    // Window 2 is offloaded but sits between windows 1 and 3. Its shadow
    // anchor must stay ahead of window 3 and must not steal or suppress the
    // feedback of the windows around it.
    let sources = ordered_surface_sources(&[10, 20, 30], &[10, 20, 30], &[]);
    let surfaces = ordered_window_surfaces(
        sources,
        |source| match source {
            Shm(index) => Some(WindowId(index as u64 + 1)),
            _ => unreachable!(),
        },
        None,
        Some(Shm(1)),
    );
    assert_eq!(
        surfaces,
        vec![
            painted(Shm(0), Some(WindowId(1)), true),
            shadow_only(Shm(1), WindowId(2)),
            painted(Shm(2), Some(WindowId(3)), true),
        ]
    );
}

#[test]
fn unowned_surfaces_do_not_receive_window_feedback() {
    use OrderedSurfaceSource::Shm;
    use tessera_desktop::window::WindowId;
    let surfaces = ordered_window_surfaces(
        vec![Shm(0), Shm(1)],
        |source| (source == Shm(0)).then_some(WindowId(1)),
        None,
        None,
    );
    assert_eq!(
        surfaces,
        vec![
            painted(Shm(0), Some(WindowId(1)), true),
            painted(Shm(1), None, false),
        ]
    );
}

#[test]
fn test_inv_arch_161_outer_shadow_is_not_overlay_scene_feedback() {
    use tessera_desktop::window::{Window, WindowId};
    let mut window = Window {
        id: WindowId(7),
        size: tessera_primitives::Size { w: 640, h: 480 },
        layout_role: tessera_desktop::layout::LayoutRole::Floating,
        ..Default::default()
    };
    // A plain floating window casts a shadow but does not modulate its own
    // pixels, so it stays an overlay candidate.
    assert!(window_casts_shadow(&window));
    assert!(!window_modulates_own_pixels(&window));

    window.attention_pulse = true;
    assert!(window_modulates_own_pixels(&window));
    window.attention_pulse = false;
    window.suspended_by_modal = true;
    assert!(window_modulates_own_pixels(&window));
}

#[test]
fn modifier_preference_is_stable_and_keeps_linear_last() {
    let tiled_a = 0x100;
    let tiled_b = 0x200;
    let mut modifiers = vec![
        drm_fmt::DRM_FORMAT_MOD_LINEAR,
        tiled_a,
        drm_fmt::DRM_FORMAT_MOD_LINEAR,
        tiled_b,
    ];
    prefer_native_modifiers(&mut modifiers);
    assert_eq!(
        modifiers,
        vec![
            tiled_a,
            tiled_b,
            drm_fmt::DRM_FORMAT_MOD_LINEAR,
            drm_fmt::DRM_FORMAT_MOD_LINEAR,
        ]
    );
}

#[test]
fn reusable_dmabuf_wait_is_once_per_commit_generation() {
    assert!(reusable_acquire_wait_required(7, 8, 12));
    assert!(!reusable_acquire_wait_required(8, 8, 12));
    assert!(!reusable_acquire_wait_required(7, 8, -1));
}

/// GC drops only the textures for ids not present in the live set. The
/// cache itself is empty here (no gfx device in unit tests), but the
/// bookkeeping on `failed_imports` is exercised by the same path.
#[test]
fn gc_keeps_live_drops_dead() {
    let mut r = Renderer::new();
    // Simulate a prior failed import so we can verify GC drops its record.
    r.failed_imports.insert(7, ());
    r.failed_imports.insert(9, ());
    // Live set: 7 stays, 9 goes.
    r.gc([7usize].into_iter());
    assert!(
        r.failed_imports.contains_key(&7),
        "live id should be retained"
    );
    assert!(
        !r.failed_imports.contains_key(&9),
        "dead id should be collected"
    );
}

/// Subsurfaces re-use the same cache as toplevels (keyed by surface id).
/// Verify that calling `gc` with both id sets keeps both alive.
#[test]
fn gc_keeps_both_toplevel_and_subsurface_ids() {
    let mut r = Renderer::new();
    r.failed_imports.insert(1, ());
    r.failed_imports.insert(2, ());
    r.gc([1usize, 2].into_iter());
    assert!(r.failed_imports.contains_key(&1));
    assert!(r.failed_imports.contains_key(&2));
}

/// `Transform::Normal` returns a borrowed Cow — no allocation, no copy.
#[test]
fn transform_normal_is_borrowed() {
    let pixels = vec![0u8; 8 * 4]; // 8 pixels, BGRA8
    let out = transform_pixels(&pixels, 8, 1, Transform::Normal);
    assert!(matches!(out, Cow::Borrowed(_)));
}

/// Rotate90 of a 2×2 grid swaps axes. Construct a grid with distinct
/// pixels per cell and verify the rotation places each in the right
/// destination cell.
#[test]
fn transform_rotate90_swaps_axes_and_places_pixels() {
    // 2×2 grid, each pixel is BGRA8 with a unique value in the R channel.
    // Layout:  A=0x10 at (0,0)   B=0x20 at (1,0)
    //          C=0x30 at (0,1)   D=0x40 at (1,1)
    let pixels = [
        0x10, 0, 0, 0xff, 0x20, 0, 0, 0xff, // row 0: A B
        0x30, 0, 0, 0xff, 0x40, 0, 0, 0xff, // row 1: C D
    ];
    let out = transform_pixels(&pixels, 2, 2, Transform::Rotate90);
    let owned = match out {
        Cow::Owned(v) => v,
        _ => panic!("rotate90 should own its output"),
    };
    // Rotate90 means buffer is 90° CCW from upright; display applies
    // 90° CW. Result of rotating  A B  by 90° CW:
    //                        C D
    //   C A
    //   D B
    let r = |x: usize, y: usize| owned[(y * 2 + x) * 4];
    assert_eq!(r(0, 0), 0x30, "top-left should be C");
    assert_eq!(r(1, 0), 0x10, "top-right should be A");
    assert_eq!(r(0, 1), 0x40, "bottom-left should be D");
    assert_eq!(r(1, 1), 0x20, "bottom-right should be B");
}

/// A 3×1 buffer rotated 90° becomes a 1×3 buffer (axes swap).
#[test]
fn transform_rotate90_swaps_axes_for_non_square() {
    let pixels = [
        0x10, 0, 0, 0xff, // (0,0)=A
        0x20, 0, 0, 0xff, // (1,0)=B
        0x30, 0, 0, 0xff, // (2,0)=C
    ];
    let (tw, th) = transformed_dims(3, 1, Transform::Rotate90);
    assert_eq!((tw, th), (1, 3));
    let out = transform_pixels(&pixels, 3, 1, Transform::Rotate90);
    let owned = match out {
        Cow::Owned(v) => v,
        _ => panic!("should own"),
    };
    // 1×3 layout.
    assert_eq!(owned.len(), 3 * 4);
}

/// Rotate180 reverses both axes.
#[test]
fn transform_rotate180_reverses_both_axes() {
    let pixels = [
        0x10, 0, 0, 0xff, 0x20, 0, 0, 0xff, // A B
        0x30, 0, 0, 0xff, 0x40, 0, 0, 0xff, // C D
    ];
    let out = transform_pixels(&pixels, 2, 2, Transform::Rotate180);
    let owned = match out {
        Cow::Owned(v) => v,
        _ => panic!("should own"),
    };
    // 180° of  A B  ->  D C
    //         C D      B A
    let r = |x: usize, y: usize| owned[(y * 2 + x) * 4];
    assert_eq!(r(0, 0), 0x40);
    assert_eq!(r(1, 0), 0x30);
    assert_eq!(r(0, 1), 0x20);
    assert_eq!(r(1, 1), 0x10);
}

/// FlipHorizontal mirrors within each row.
#[test]
fn transform_flip_horizontal_mirrors_row() {
    let pixels = [
        0x10, 0, 0, 0xff, 0x20, 0, 0, 0xff, // A B
        0x30, 0, 0, 0xff, 0x40, 0, 0, 0xff, // C D
    ];
    let out = transform_pixels(&pixels, 2, 2, Transform::FlipHorizontal);
    let owned = match out {
        Cow::Owned(v) => v,
        _ => panic!("should own"),
    };
    // Flip X:  A B  ->  B A
    //          C D      D C
    let r = |x: usize, y: usize| owned[(y * 2 + x) * 4];
    assert_eq!(r(0, 0), 0x20);
    assert_eq!(r(1, 0), 0x10);
    assert_eq!(r(0, 1), 0x40);
    assert_eq!(r(1, 1), 0x30);
}

/// Genie strips leave the destination untouched at progress zero.
#[test]
fn genie_strips_are_undeformed_at_progress_zero() {
    let target = tessera_primitives::Point { x: 500, y: 1000 };
    let strips = genie_strips(100.0, 50.0, 400.0, 240.0, target, 0.0);
    assert_eq!(strips.len(), GENIE_STRIPS);
    let n = GENIE_STRIPS as f32;
    for (i, strip) in strips.iter().enumerate() {
        assert_eq!(strip.dst_x, 100.0, "strip {i} x");
        assert_eq!(strip.dst_w, 400.0, "strip {i} w");
        assert!((strip.dst_y - (50.0 + 240.0 * i as f32 / n)).abs() < 1e-4);
        assert!((strip.src_v - i as f32 / n).abs() < 1e-6);
        assert!((strip.src_dv - 1.0 / n).abs() < 1e-6);
    }
}

/// The pinch strengthens toward the bottom edge and funnels the lowest
/// strip onto the icon's centre as progress completes.
#[test]
fn genie_strips_funnel_the_bottom_edge_into_the_icon() {
    let target = tessera_primitives::Point { x: 700, y: 1000 };
    let strips = genie_strips(100.0, 50.0, 400.0, 240.0, target, 1.0);
    let widths: Vec<f32> = strips.iter().map(|strip| strip.dst_w).collect();
    assert!(
        widths.windows(2).all(|pair| pair[0] >= pair[1]),
        "pinch widens downward: {widths:?}"
    );
    let top = strips.first().unwrap();
    assert!(top.dst_w > 300.0, "top edge barely pinches: {top:?}");
    let bottom = strips.last().unwrap();
    let bottom_centre = bottom.dst_x + bottom.dst_w * 0.5;
    assert!(
        (bottom_centre - 700.0).abs() < 30.0,
        "bottom edge converges on the icon: {bottom:?}"
    );
    assert!(
        bottom.dst_w < 200.0,
        "bottom edge nearly closes: {bottom:?}"
    );
    // Vertical coverage stays intact: the funnel is horizontal only.
    let covered = strips.iter().map(|strip| strip.dst_h).sum::<f32>();
    assert!((covered - 240.0).abs() < 1e-3);
}

fn shm_frame<'a>(
    width: i32,
    height: i32,
    geometry: tessera_primitives::SurfaceGeometry,
    damage: &'a [tessera_primitives::Rect],
    damage_full: bool,
) -> SurfacePixels<'a> {
    SurfacePixels {
        format_opaque: false,
        id: 1,
        window: None,
        width,
        height,
        generation: 1,
        pixels: tessera_primitives::SurfaceBytes::Cpu(&[]),
        geometry,
        damage,
        damage_full,
        opaque_region: None,
        color: None,
    }
}

#[test]
fn shm_upload_plan_distinguishes_full_empty_and_region() {
    use tessera_primitives::{Rect, Size, SurfaceGeometry};

    let geometry = SurfaceGeometry {
        viewport_dst: Some(Size { w: 4, h: 2 }),
        ..Default::default()
    };
    assert_eq!(
        plan_shm_upload(&shm_frame(8, 4, geometry, &[], true)),
        ShmUploadPlan::Full
    );
    assert_eq!(
        plan_shm_upload(&shm_frame(8, 4, geometry, &[], false)),
        ShmUploadPlan::None,
        "an empty non-full list is a visible no-op, not a full upload"
    );
    assert_eq!(
        plan_shm_upload(&shm_frame(8, 4, geometry, &[Rect::new(4, 0, 1, 1)], false,)),
        ShmUploadPlan::None,
        "damage outside the surface must not fall back to a full upload"
    );
    // A 4x2 viewport destination over an 8x4 buffer maps 2:1.
    assert_eq!(
        plan_shm_upload(&shm_frame(8, 4, geometry, &[Rect::new(1, 1, 2, 1)], false,)),
        ShmUploadPlan::Region(Rect::new(2, 2, 4, 2))
    );
}

#[test]
fn preview_uploads_charge_actual_damage_and_leave_overflow_for_draw() {
    use tessera_primitives::{Rect, SurfaceGeometry};

    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let surface = optics_gfx::Surface::offscreen_readback(&device, 320, 240).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
    let mut renderer = Renderer::new();
    let initial = vec![0u8; 320 * 240 * 4];
    let mut updated = initial.clone();
    for row in updated.chunks_exact_mut(320 * 4).take(128) {
        row[..256 * 4].fill(255);
    }
    let half_budget = [Rect::new(0, 0, 256, 128)];
    let mut sources = [1, 2, 3, 4].map(|id| {
        let mut source = shm_frame(320, 240, SurfaceGeometry::default(), &half_budget, true);
        source.id = id;
        source.pixels = tessera_primitives::SurfaceBytes::Cpu(&initial);
        source
    });
    let mut draw = |renderer: &mut Renderer, sources: &[SurfacePixels<'_>]| {
        let mut frame = surface.begin_frame().unwrap();
        let session = canvas
            .begin_session(&mut frame, optics_gfx::CanvasPassOptions::default())
            .unwrap();
        renderer.draw_toplevels(&device, &session, sources, (0.0, 0.0));
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
    };
    draw(&mut renderer, &sources);
    for source in &mut sources {
        source.generation += 1;
        source.pixels = tessera_primitives::SurfaceBytes::Cpu(&updated);
        source.damage_full = source.id == 1;
    }
    renderer.prepare_pending_shm(&device, &sources);
    let generations = |r: &Renderer| [1, 2, 3, 4].map(|id| r.cache[&id].generation);
    assert_eq!(generations(&renderer), [1, 2, 2, 1]);
    draw(&mut renderer, &sources);
    assert_eq!(generations(&renderer), [2; 4]);
}

#[test]
fn pending_flip_upload_reuses_the_texture_and_draw_reads_the_new_region() {
    use tessera_primitives::{Rect, SurfaceGeometry};
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let surface = optics_gfx::Surface::offscreen_readback(&device, 4, 2).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
    let mut renderer = Renderer::new();
    let mut pixels = [0u8; 32];
    for p in pixels.chunks_exact_mut(4) {
        p[3] = 255;
    }
    let damage = [Rect::new(1, 1, 1, 1)];
    let mut source = shm_frame(4, 2, SurfaceGeometry::default(), &damage, true);
    source.pixels = tessera_primitives::SurfaceBytes::Cpu(&pixels);
    let mut draw = |renderer: &mut Renderer, source: &SurfacePixels<'_>| {
        let mut frame = surface.begin_frame().unwrap();
        let session = canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(0xff00_0000),
                    damage: vec![],
                },
            )
            .unwrap();
        renderer.draw_toplevels(&device, &session, std::slice::from_ref(source), (0.0, 0.0));
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
    };
    renderer.prepare_pending_shm(&device, std::slice::from_ref(&source));
    assert!(renderer.cache.is_empty());
    draw(&mut renderer, &source);
    let handle = renderer.cache[&source.id].image.as_raw();
    let mut updated = pixels;
    updated[22] = 255;
    source.pixels = tessera_primitives::SurfaceBytes::Cpu(&updated);
    source.damage_full = false;
    source.generation += 1;
    renderer.prepare_pending_shm(&device, std::slice::from_ref(&source));
    assert_eq!(renderer.cache[&source.id].generation, source.generation);
    assert_eq!(renderer.cache[&source.id].image.as_raw(), handle);
    draw(&mut renderer, &source);
    let mut rgba = [0u8; 32];
    surface.read_pixels(&mut rgba).unwrap();
    assert!(rgba[20] >= 253);
    assert!(rgba[16] <= 2 && rgba[24] <= 2);

    // A clipped panel may reuse a slot containing arbitrary old pixels
    // outside its committed footprint. They must never reach the output.
    source.geometry.output_clip = Some(Rect::new(1, 1, 1, 1));
    let opaque_white = [255u8; 32];
    source.pixels = tessera_primitives::SurfaceBytes::Cpu(&opaque_white);
    source.damage_full = true;
    source.generation += 1;
    draw(&mut renderer, &source);
    surface.read_pixels(&mut rgba).unwrap();
    for (index, pixel) in rgba.chunks_exact(4).enumerate() {
        assert!(
            if index == 5 {
                pixel[0] >= 253
            } else {
                pixel[0] <= 2
            },
            "{index}: {pixel:?}"
        );
    }
}

/// `destination_size` covers the four viewport/scale combinations.
#[test]
fn destination_size_handles_viewport_and_scale() {
    use tessera_primitives::Rect;
    use tessera_primitives::Size;

    // No viewport, scale 1: post-transform buffer dims as-is.
    let (w, h) = destination_size((100, 50), None, None, 1);
    assert_eq!((w, h), (100.0, 50.0));

    // No viewport, scale 2: client committed at 2× the logical size.
    let (w, h) = destination_size((100, 50), None, None, 2);
    assert_eq!((w, h), (50.0, 25.0));

    // Source-only: coordinates are already after buffer scale.
    let src = Rect::new(10, 10, 80, 40);
    let (w, h) = destination_size((100, 50), Some(src), None, 1);
    assert_eq!((w, h), (80.0, 40.0));
    let (w, h) = destination_size((100, 50), Some(src), None, 2);
    assert_eq!((w, h), (80.0, 40.0));

    // Destination wins regardless of scale (already logical px).
    let dst = Size { w: 30, h: 20 };
    let (w, h) = destination_size((100, 50), Some(src), Some(dst), 1);
    assert_eq!((w, h), (30.0, 20.0));
    let (w, h) = destination_size((100, 50), Some(src), Some(dst), 2);
    assert_eq!((w, h), (30.0, 20.0));

    // Destination-only with scale: dst taken as-is, source falls back
    // to whole buffer (UV math), scale ignored on dst.
    let (w, h) = destination_size((100, 50), None, Some(dst), 2);
    assert_eq!((w, h), (30.0, 20.0));
}

/// A malformed `buffer_scale <= 0` is clamped to 1 rather than producing
/// a divide-by-zero or negative destination. The server and
/// `SurfaceGeometry::default` both ensure `>= 1`, so this is defence in
/// depth.
#[test]
fn destination_size_clamps_nonpositive_scale() {
    let (w, h) = destination_size((100, 50), None, None, 0);
    assert_eq!((w, h), (100.0, 50.0));
}

/// A scale-2 buffer is 3072x1920 pixels but its opaque region is still
/// expressed in the 1536x960 surface coordinate space. A full-surface
/// region must therefore produce exactly one full opaque blit, not a
/// half-sized opaque piece plus a second enlarged copy of the texture.
#[test]
fn opaque_split_uses_surface_coordinates_at_hidpi_scale() {
    let region = [tessera_primitives::Rect::new(0, 0, 1536, 960)];
    let (opaque, blended) =
        split_opaque_blit((0.0, 0.0, 1536.0, 960.0), (1536, 960), Some(&region));

    assert_eq!(
        opaque,
        Some(BlitRect {
            dst_x: 0.0,
            dst_y: 0.0,
            dst_w: 1536.0,
            dst_h: 960.0,
            src_u: 0.0,
            src_v: 0.0,
            src_du: 1.0,
            src_dv: 1.0,
        })
    );
    assert!(blended.is_empty());
}

/// Client-owned region coordinates may approach the i32 limits. Clipping
/// must reject an entirely out-of-bounds rectangle without overflowing its
/// far-edge addition or disturbing the full blended fallback.
#[test]
fn opaque_split_saturates_extreme_client_rect_edges() {
    let region = [tessera_primitives::Rect::new(
        i32::MAX - 4,
        i32::MAX - 4,
        100,
        100,
    )];
    let (opaque, blended) = split_opaque_blit((0.0, 0.0, 128.0, 64.0), (128, 64), Some(&region));

    assert!(opaque.is_none());
    assert_eq!(
        blended,
        vec![BlitRect {
            dst_x: 0.0,
            dst_y: 0.0,
            dst_w: 128.0,
            dst_h: 64.0,
            src_u: 0.0,
            src_v: 0.0,
            src_du: 1.0,
            src_dv: 1.0,
        }]
    );
}

/// Transition scaling changes only the destination mapping; the source UV
/// remains normalised against the original surface logical extent.
#[test]
fn opaque_split_scales_destination_without_rescaling_source_uv() {
    let region = [tessera_primitives::Rect::new(0, 0, 1536, 120)];
    let (opaque, blended) =
        split_opaque_blit((10.0, 20.0, 3072.0, 1920.0), (1536, 960), Some(&region));

    let opaque = opaque.unwrap();
    assert_eq!(opaque.dst_x, 10.0);
    assert_eq!(opaque.dst_y, 20.0);
    assert_eq!(opaque.dst_w, 3072.0);
    assert_eq!(opaque.dst_h, 240.0);
    assert_eq!(opaque.src_u, 0.0);
    assert_eq!(opaque.src_v, 0.0);
    assert_eq!(opaque.src_du, 1.0);
    assert_eq!(opaque.src_dv, 0.125);

    assert_eq!(blended.len(), 1);
    assert_eq!(blended[0].dst_y, 260.0);
    assert_eq!(blended[0].dst_h, 1680.0);
    assert_eq!(blended[0].src_v, 0.125);
    assert_eq!(blended[0].src_dv, 0.875);
}

#[test]
fn viewport_source_converts_post_scale_coordinates_to_buffer_uvs() {
    let src = tessera_primitives::Rect::new(10, 5, 30, 20);
    assert_eq!(viewport_uv(src, (200, 100), 2), (0.1, 0.1, 0.3, 0.4));
}

#[test]
fn mixed_backing_sources_follow_compositor_order() {
    let sources = ordered_surface_sources(&[10, 20, 30], &[10, 30], &[20]);
    assert_eq!(
        sources,
        vec![
            OrderedSurfaceSource::Shm(0),
            OrderedSurfaceSource::Dmabuf(0),
            OrderedSurfaceSource::Shm(1),
        ]
    );
}

#[test]
fn mixed_backing_window_chrome_does_not_escape_its_tree_order() {
    // Window A's dma-buf chrome must be drawn before the shm root of
    // foreground window B. A global dma-buf pass would reverse them.
    let sources = ordered_surface_sources(&[10, 11, 20, 21], &[10, 20], &[11, 21]);
    assert_eq!(
        sources,
        vec![
            OrderedSurfaceSource::Shm(0),
            OrderedSurfaceSource::Dmabuf(0),
            OrderedSurfaceSource::Shm(1),
            OrderedSurfaceSource::Dmabuf(1),
        ]
    );
}

#[test]
fn a_frame_missing_from_the_authoritative_order_stays_hidden() {
    let sources = ordered_surface_sources(&[10], &[10, 20], &[]);
    assert_eq!(sources, vec![OrderedSurfaceSource::Shm(0)]);
}

#[test]
fn workspace_filter_is_closed_to_foreign_and_unowned_surfaces() {
    use tessera_desktop::window::WindowId;

    let filter = HashSet::from([WindowId(2)]);
    assert!(surface_passes_window_filter(
        Some(WindowId(2)),
        Some(&filter)
    ));
    assert!(!surface_passes_window_filter(
        Some(WindowId(1)),
        Some(&filter)
    ));
    assert!(!surface_passes_window_filter(None, Some(&filter)));
    assert!(surface_passes_window_filter(None, None));
}

#[test]
fn mapped_surface_modulation_separates_brightness_from_opacity() {
    let style = MappedSurfaceStyle {
        opacity: 0.5,
        brightness: 0.75,
        rounded_clip: tessera_primitives::Rect::new(0, 0, 100, 80),
        corner_radius: 12.0,
    };
    assert_eq!(mapped_surface_modulation(style), (191, 128));
    assert_eq!(
        mapped_surface_modulation(MappedSurfaceStyle {
            opacity: f32::NAN,
            brightness: f32::NAN,
            ..style
        }),
        (255, 255)
    );
}

#[test]
fn shadow_follows_direct_resize_eligibility() {
    let mut window = tessera_desktop::window::Window::new(tessera_desktop::window::WindowId(1));
    window.size = tessera_primitives::Size { w: 640, h: 480 };
    window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
    assert!(window_casts_shadow(&window));

    window.state.maximized = true;
    assert!(!window_casts_shadow(&window));
    window.state.maximized = false;
    window.read_only = true;
    assert!(!window_casts_shadow(&window));
    window.read_only = false;
    window.layout_role = tessera_desktop::layout::LayoutRole::Tiled;
    assert!(!window_casts_shadow(&window));
}

#[test]
fn evict_surface_purges_cached_textures_immediately() {
    let mut renderer = Renderer::new();
    // Insert dummy failed import and verify evict clears it
    renderer.failed_imports.insert(42, ());
    assert!(renderer.failed_imports.contains_key(&42));
    renderer.evict_surface(42);
    assert!(!renderer.failed_imports.contains_key(&42));
}

#[test]
fn shm_upload_format_uses_srgb_for_opaque_untagged_and_rebuilds_on_change() {
    use tessera_primitives::{SurfaceGeometry, color::ContentColor};

    let color = ContentColor::Icc(std::sync::Arc::from([]));
    assert_eq!(
        shm_upload_format(true, None),
        (optics_gfx::Format::Bgra8Srgb, true)
    );
    assert_eq!(
        shm_upload_format(false, None),
        (optics_gfx::Format::Bgra8Unorm, false)
    );
    assert_eq!(
        shm_upload_format(true, Some(&color)),
        (optics_gfx::Format::Bgra8Unorm, false)
    );

    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let surface = optics_gfx::Surface::offscreen_readback(&device, 64, 64).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
    let mut renderer = Renderer::new();
    let pixels = vec![255u8; 32 * 32 * 4];
    let mut frame_src = shm_frame(32, 32, SurfaceGeometry::default(), &[], true);
    frame_src.id = 7;
    frame_src.pixels = tessera_primitives::SurfaceBytes::Cpu(&pixels);
    frame_src.format_opaque = true;

    let mut draw = |renderer: &mut Renderer, src: &SurfacePixels<'_>| {
        let mut frame = surface.begin_frame().unwrap();
        let session = canvas
            .begin_session(&mut frame, optics_gfx::CanvasPassOptions::default())
            .unwrap();
        renderer.draw_toplevels(&device, &session, std::slice::from_ref(src), (0.0, 0.0));
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
    };

    draw(&mut renderer, &frame_src);
    assert!(
        renderer.cache[&7].is_srgb,
        "opaque untagged SHM must use Bgra8Srgb"
    );

    // Flipping format_opaque must invalidate and rebuild the cached image even at the same generation.
    frame_src.format_opaque = false;
    draw(&mut renderer, &frame_src);
    assert!(
        !renderer.cache[&7].is_srgb,
        "translucent SHM must rebuild as Bgra8Unorm"
    );
}

#[test]
fn opaque_rounded_preview_three_band_split_matches_unsplit_pixels() {
    use tessera_primitives::{Rect, SurfaceGeometry, WindowId};

    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let (surf_w, surf_h) = (200u32, 160u32);
    let cell = Rect::new(20, 20, 160, 120);
    let mut pixels = vec![0u8; (cell.size.w * cell.size.h * 4) as usize];
    for y in 0..cell.size.h {
        for x in 0..cell.size.w {
            let idx = ((y * cell.size.w + x) * 4) as usize;
            pixels[idx] = ((x * 255) / cell.size.w) as u8; // B
            pixels[idx + 1] = ((y * 255) / cell.size.h) as u8; // G
            pixels[idx + 2] = (((x + y) * 255) / (cell.size.w + cell.size.h)) as u8; // R
            pixels[idx + 3] = 255; // A (fully opaque)
        }
    }

    let render = |format_opaque: bool| -> Vec<u8> {
        let surface = optics_gfx::Surface::offscreen_readback(&device, surf_w, surf_h).unwrap();
        let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
        let mut renderer = Renderer::new();
        let mut src = shm_frame(
            cell.size.w,
            cell.size.h,
            SurfaceGeometry::default(),
            &[],
            true,
        );
        src.id = 1;
        src.window = Some(WindowId(1));
        src.pixels = tessera_primitives::SurfaceBytes::Cpu(&pixels);
        src.format_opaque = format_opaque;
        let shm = [src];
        let batch = PreviewSurfaces::new(&[1], &shm, &[]);
        let map = |_: Option<WindowId>, _: Rect| cell;
        let style = MappedSurfaceStyle {
            opacity: 1.0,
            brightness: 1.0,
            rounded_clip: cell,
            corner_radius: 16.0,
        };
        let mut frame = surface.begin_frame().unwrap();
        let session = canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(0xff20_3040),
                    ..Default::default()
                },
            )
            .unwrap();
        renderer.draw_preview_window(&device, &session, &batch, WindowId(1), &map, style);
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
        let mut out = vec![0u8; (surf_w * surf_h * 4) as usize];
        surface.read_pixels(&mut out).unwrap();
        out
    };

    let split = render(true);
    let unsplit = render(false);
    assert_eq!(split.len(), unsplit.len());
    let max_diff = split
        .iter()
        .zip(&unsplit)
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_diff <= 1,
        "3-band BLEND_SRC + Bgra8Srgb rounded preview diverged from unsplit path by {max_diff} LSB"
    );
}

#[test]
fn video_matrix_and_quantization_are_independent() {
    use optics_gfx::{Format, YcbcrMatrix};
    use tessera_primitives::color::{ColorRange, YuvCoefficients};
    for format in [Format::Nv12, Format::P010] {
        for (coeff, matrix) in [
            (YuvCoefficients::Bt601, YcbcrMatrix::Bt601),
            (YuvCoefficients::Bt709, YcbcrMatrix::Bt709),
            (YuvCoefficients::Bt2020, YcbcrMatrix::Bt2020),
        ] {
            for range in [ColorRange::Full, ColorRange::Limited] {
                let rep = video_representation(format, Some((coeff, range))).unwrap();
                assert_eq!(rep.matrix, matrix);
                assert_eq!(rep.full_range, range == ColorRange::Full);
            }
        }
        assert!(video_representation(format, None).is_none());
        assert!(
            video_representation(format, Some((YuvCoefficients::Identity, ColorRange::Full)))
                .is_none()
        );
    }
    assert!(
        video_representation(
            Format::Bgra8Unorm,
            Some((YuvCoefficients::Bt709, ColorRange::Limited))
        )
        .is_none()
    );
}
