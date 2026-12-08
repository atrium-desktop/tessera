//! `[INV-ARCH-92]` Placement is the single mapping authority.
//!
//! Three sites resolve where a surface lands on the output: the renderer's
//! blit (`destination_size`, this module), the damage pass
//! (`SurfacePlacement::resolve`, `presentation::damage`), and the
//! ownership/occlusion query (`SurfacePresentation::logical_extent`,
//! `tessera-desktop`). A damage rectangle that disagrees with the drawn
//! rectangle is a stale pixel or a wasted repaint, and neither shows up in
//! a test that only inspects one site.
//!
//! This test walks a matrix of viewport, scale, transform, and transition
//! states and asserts the renderer and the damage pass agree exactly.

use super::*;
use presentation::SurfacePlacement;
use tessera_primitives::{Rect, Size, SurfaceGeometry, Transform};

/// The renderer's destination extent, modelled exactly as the draw path
/// computes it: `destination_size` for the base extent, then the
/// transition override applied afterwards (see the `transition_size` arm in
/// `draw_client_scene`, which rewrites `dst_w`/`dst_h` when a transition is
/// in flight and no placement map owns the rect).
fn renderer_extent(geometry: &SurfaceGeometry, width: i32, height: i32) -> (i32, i32) {
    let (tw, th) = transformed_dims(width, height, geometry.transform);
    let (w, h) = destination_size(
        (tw, th),
        geometry.viewport_src,
        geometry.viewport_dst,
        geometry.buffer_scale,
    );
    if let Some(size) = geometry.transition_size {
        return (size.w.max(1), size.h.max(1));
    }
    (w.round() as i32, h.round() as i32)
}

fn cases() -> Vec<(&'static str, SurfaceGeometry, i32, i32)> {
    let base = SurfaceGeometry::default();
    vec![
        ("plain", base, 800, 600),
        (
            "buffer scale 2",
            SurfaceGeometry {
                buffer_scale: 2,
                ..base
            },
            1600,
            1200,
        ),
        (
            "viewport destination",
            SurfaceGeometry {
                viewport_dst: Some(Size { w: 512, h: 384 }),
                ..base
            },
            1024,
            768,
        ),
        (
            "viewport source crop",
            SurfaceGeometry {
                viewport_src: Some(Rect::new(100, 100, 400, 300)),
                ..base
            },
            800,
            600,
        ),
        (
            "scale 2 plus destination",
            SurfaceGeometry {
                buffer_scale: 2,
                viewport_dst: Some(Size { w: 300, h: 200 }),
                ..base
            },
            1600,
            1200,
        ),
        (
            "rotate 90",
            SurfaceGeometry {
                transform: Transform::Rotate90,
                ..base
            },
            800,
            600,
        ),
        (
            "transition overrides destination",
            SurfaceGeometry {
                viewport_dst: Some(Size { w: 400, h: 300 }),
                transition_size: Some(Size { w: 200, h: 150 }),
                ..base
            },
            400,
            300,
        ),
        (
            "fullscreen HiDPI viewport",
            SurfaceGeometry {
                buffer_scale: 2,
                viewport_src: Some(Rect::new(0, 0, 3072, 1920)),
                viewport_dst: Some(Size { w: 1536, h: 960 }),
                ..base
            },
            3072,
            1920,
        ),
        (
            // A crop whose origin is non-zero *moves* where the visible
            // content begins. This is the case that a scale-only map gets
            // silently wrong.
            "offset source crop",
            SurfaceGeometry {
                viewport_src: Some(Rect::new(100, 100, 400, 300)),
                ..base
            },
            800,
            600,
        ),
        (
            "offset source crop with scaled destination",
            SurfaceGeometry {
                viewport_src: Some(Rect::new(200, 100, 400, 300)),
                viewport_dst: Some(Size { w: 200, h: 150 }),
                ..base
            },
            800,
            600,
        ),
        (
            "offset crop, buffer scale, transition",
            SurfaceGeometry {
                buffer_scale: 2,
                viewport_src: Some(Rect::new(50, 50, 300, 200)),
                transition_size: Some(Size { w: 120, h: 80 }),
                ..base
            },
            1600,
            1200,
        ),
    ]
}

#[test]
fn test_inv_arch_92_renderer_and_damage_resolve_the_same_extent() {
    for (name, geometry, width, height) in cases() {
        let drawn = renderer_extent(&geometry, width, height);
        let placement = SurfacePlacement::resolve(&geometry, width, height);
        assert_eq!(
            placement.dest_extent, drawn,
            "{name}: damage placement destination {:?} disagrees with the drawn extent {drawn:?}",
            placement.dest_extent
        );
    }
}

#[test]
fn test_inv_arch_92_placement_rect_matches_the_drawn_rect() {
    for (name, geometry, width, height) in cases() {
        let mut geometry = geometry;
        geometry.position = tessera_primitives::Point { x: 37, y: 41 };
        let (w, h) = renderer_extent(&geometry, width, height);
        let placement = SurfacePlacement::resolve(&geometry, width, height);
        assert_eq!(
            placement.rect(),
            Rect::new(37, 41, w, h),
            "{name}: placement rect disagrees with the drawn rect"
        );
    }
}

/// The renderer draws the visible content at `geometry.position`, whatever
/// the viewport crop is. Damage is in surface coordinates, so the surface's
/// own origin must land at `geometry.position`; a viewport crop belongs to
/// the surface→buffer conversion and must not shift the output damage.
#[test]
fn test_inv_arch_92_damage_at_the_surface_origin_lands_at_the_drawn_origin() {
    for (name, geometry, width, height) in cases() {
        let mut geometry = geometry;
        geometry.position = tessera_primitives::Point { x: 37, y: 41 };
        let placement = SurfacePlacement::resolve(&geometry, width, height);
        let landed = placement
            .place(Rect::new(0, 0, 1, 1))
            .unwrap_or_else(|| panic!("{name}: the surface origin must map onto the output"));
        assert_eq!(
            (landed.origin.x, landed.origin.y),
            (37, 41),
            "{name}: damage at the surface origin landed at {landed:?}, but the renderer \
                 draws the visible content at (37, 41)"
        );
        // The far edge of a full-surface damage is exactly the drawn rect.
        assert_eq!(
            placement.place_damage(&[], true),
            vec![placement.rect()],
            "{name}: whole-surface damage disagrees with the drawn rect"
        );
    }
}

#[test]
fn test_inv_arch_93_full_surface_damage_covers_exactly_the_drawn_rect() {
    // The explicit full verdict must produce exactly the rectangle the
    // renderer draws, never a larger one. An empty non-full list is a
    // no-op and must not reach this path.
    for (name, geometry, width, height) in cases() {
        let placement = SurfacePlacement::resolve(&geometry, width, height);
        let rects = placement.place_damage(&[], true);
        assert_eq!(rects.len(), 1, "{name}: expected one whole-surface rect");
        assert_eq!(
            rects[0],
            placement.rect(),
            "{name}: whole-surface damage does not match the drawn rect"
        );
    }
}

#[test]
fn test_inv_arch_172_hole_punch_clears_underlay_rect_and_composites_above() {
    let Ok(device) = optics_gfx::Device::new(true, &[], &[], 0) else {
        return;
    };
    let surface = optics_gfx::Surface::offscreen(&device, 16, 16).expect("offscreen surface");
    let mut canvas = optics_gfx::Canvas::new(&surface).expect("canvas");
    let mut frame = surface
        .begin_frame_timeout_with_damage(1_000_000_000, &optics_gfx::Damage::Full)
        .expect("begin frame");
    let session = canvas
        .begin_session(
            &mut frame,
            optics_gfx::CanvasPassOptions {
                clear: Some(optics_gfx::rgba(40, 80, 120, 255)),
                damage: Vec::new(),
            },
        )
        .expect("begin session");
    // Punch a transparent (0, 0, 0, 0) hole at [4..12, 4..12].
    crate::punch_underlay_hole_rect(&session, Rect::new(4, 4, 8, 8));
    // Composite an opaque red subtitle/control strip across [8..12, 4..12] above the hole.
    session.fill_rect(8.0, 4.0, 4.0, 8.0, optics_gfx::rgba(220, 30, 40, 255));
    session.end().expect("end session");
    frame.submit().expect("submit").present().expect("present");

    let mut rgba = vec![0u8; 16 * 16 * 4];
    surface.read_pixels(&mut rgba).expect("read pixels");
    let px = |x: usize, y: usize| {
        let i = (y * 16 + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    // Outside hole: original opaque background preserved.
    assert_eq!(px(1, 1)[3], 255, "background outside hole must stay opaque");
    assert!(
        px(1, 1)[2] > px(1, 1)[0],
        "background blue dominates red: {:?}",
        px(1, 1)
    );
    // Inside uncovered hole: completely transparent (0, 0, 0, 0) for KMS underlay show-through.
    assert_eq!(
        px(5, 6),
        [0, 0, 0, 0],
        "uncovered underlay hole must be fully transparent"
    );
    // Above-hole control/subtitle: opaque red composited normally over the hole.
    let ctrl = px(10, 6);
    assert_eq!(ctrl[3], 255, "above-hole control must be opaque: {ctrl:?}");
    assert!(
        ctrl[0] > 200 && ctrl[1] < 50,
        "above-hole control must be red: {ctrl:?}"
    );
}
