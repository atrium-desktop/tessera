//! Exercise the real canvas and per-image repair ledger with a changing
//! background, as well as the pure region tests in presentation::damage.
use super::*;
use crate::presentation::{ClientDamageTracker, DesktopOcclusion, FrameDamage, SurfaceDamageFrame};
use tessera_primitives::{Point, SurfaceGeometry};

fn draw_two(
    target: &mut OffscreenTarget,
    device: &optics_gfx::Device,
    frames: &[SurfacePixels<'_>],
    damage: &FrameDamage,
) -> FrameDamage {
    target.draw_ordered(device, &[1, 2], frames, damage)
}

fn delta(
    tracker: &mut ClientDamageTracker,
    frames: &[SurfacePixels<'_>],
    scale: f32,
    size: (u32, u32),
) -> FrameDamage {
    let stack = DesktopOcclusion::from_stack(&[1, 2], frames, &[]);
    tracker
        .assess_scene(
            frames.iter().map(|f| f as &dyn SurfaceDamageFrame),
            &[],
            &stack,
        )
        .total
        .into_frame_damage(scale, size)
}

#[test]
fn repaired_images_equal_full_render_through_move_and_fade() {
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let size = (120, 90);
    let scale = 1.5;
    let mut clipped = OffscreenTarget::new(&device, size, scale, true);
    let mut reference = OffscreenTarget::new(&device, size, scale, true);
    let mut tracker = ClientDamageTracker::default();
    let front = [35u8, 170, 205, 255].repeat(49 * 37);
    let mut partial = false;
    for i in 1..=18 {
        let back = [i as u8 * 12, 0, 24, 255].repeat(80 * 60);
        let mut video = shm_frame(80, 60, SurfaceGeometry::default(), &[], true);
        video.generation = i;
        video.pixels = tessera_primitives::SurfaceBytes::Cpu(&back);
        let mut window = shm_frame(
            49,
            37,
            SurfaceGeometry {
                position: Point {
                    x: if i <= 9 { 11 } else { 26 },
                    y: 9,
                },
                transition_opacity: (14..=16).contains(&i).then_some(0.5),
                ..Default::default()
            },
            &[],
            true,
        );
        window.id = 2;
        window.pixels = tessera_primitives::SurfaceBytes::Cpu(&front);
        window.format_opaque = true;
        let frames = [video, window];
        let damage = delta(&mut tracker, &frames, scale, size);
        let repaint = draw_two(&mut clipped, &device, &frames, &damage);
        partial |= matches!(repaint,FrameDamage::Area(ref rects) if rects.len()>=4);
        draw_two(&mut reference, &device, &frames, &FrameDamage::Full);
        let actual = clipped.pixels();
        let expected = reference.pixels();
        let difference = actual.iter().zip(&expected).position(|(a, b)| a != b);
        assert_eq!(difference, None, "frame {i}, repaint {repaint:?}");
    }
    assert!(partial, "test must exercise an actual partial repair");
}

#[test]
fn raw_texture_transforms_match_upright_pixels_including_crop_and_clip() {
    use tessera_primitives::{Rect, Size};
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let mut transformed = OffscreenTarget::new(&device, (32, 32), 1.0, true);
    let mut reference = OffscreenTarget::new(&device, (32, 32), 1.0, true);
    let pixels = (0..120u8)
        .flat_map(|i| [i * 2, 127 - i, 17, 255])
        .collect::<Vec<_>>();
    for (i, t) in [
        Transform::Normal,
        Transform::Rotate90,
        Transform::Rotate180,
        Transform::Rotate270,
        Transform::FlipHorizontal,
        Transform::FlipRotate90,
        Transform::FlipRotate180,
        Transform::FlipRotate270,
    ]
    .into_iter()
    .enumerate()
    {
        let upright = transform_pixels(&pixels, 12, 10, t);
        let (w, h) = transformed_dims(12, 10, t);
        for cropped in [false, true] {
            let geometry = SurfaceGeometry {
                position: Point { x: 3, y: 5 },
                viewport_src: cropped.then(|| Rect::new(2, 1, 6, 8)),
                viewport_dst: cropped.then_some(Size { w: 12, h: 16 }),
                output_clip: cropped.then(|| Rect::new(4, 7, 10, 11)),
                transition_opacity: cropped.then_some(0.75),
                ..Default::default()
            };
            let mut raw = shm_frame(12, 10, geometry, &[], true);
            raw.geometry.transform = t;
            raw.pixels = tessera_primitives::SurfaceBytes::Cpu(&pixels);
            raw.generation = 1 + i as u64;
            let mut expected = shm_frame(w, h, geometry, &[], true);
            expected.pixels = tessera_primitives::SurfaceBytes::Cpu(&upright);
            expected.generation = raw.generation;
            draw_two(&mut transformed, &device, &[raw], &FrameDamage::Full);
            draw_two(&mut reference, &device, &[expected], &FrameDamage::Full);
            let actual = transformed.pixels();
            let upright = reference.pixels();
            let diff = actual
                .iter()
                .zip(&upright)
                .position(|(x, y)| x.abs_diff(*y) > 1);
            assert_eq!(
                diff, None,
                "{t:?} cropped={cropped} first mismatch at {diff:?}"
            );
        }
    }
}

#[test]
fn fragmented_opaque_declarations_leave_transparent_gaps_and_bound_draws() {
    use tessera_primitives::Rect;
    let mut regions = vec![Rect::new(2, 3, 30, 50)];
    regions.extend((0..500).map(|i| Rect::new(34 + i * 2, 3, 1, 50)));
    let (opaque, blended) = split_opaque_blit((0., 0., 1100., 60.), (1100, 60), Some(&regions));
    let opaque = opaque.unwrap();
    assert_eq!(blended.len(), 4);
    assert!((opaque.dst_w - 30.).abs() < 0.001);
    let area = |b: &BlitRect| b.dst_w * b.dst_h;
    assert!((area(&opaque) + blended.iter().map(area).sum::<f32>() - 66000.).abs() < 0.01);
}

#[test]
fn fragmented_cover_matches_full_blending_on_every_reused_image() {
    use tessera_primitives::Rect;
    let device = optics_gfx::Device::new(true, &[], &[], 3).unwrap();
    let size = (96, 64);
    let mut clipped = OffscreenTarget::new(&device, size, 1.0, true);
    let mut reference = OffscreenTarget::new(&device, size, 1.0, true);
    let mut tracker = ClientDamageTracker::default();
    let mut pixels = vec![0; 96 * 64 * 4];
    let mut islands = Vec::new();
    for y in (0..64).step_by(8) {
        for x in (0..96).step_by(8) {
            islands.push(Rect::new(x, y, 6, 6));
            for row in y..y + 6 {
                let start = (row * 96 + x) as usize * 4;
                pixels[start..start + 24].fill(255);
            }
        }
    }
    let mut partial = false;
    for i in 1..=9 {
        let back = [20 * i, 32, 64, 255].repeat(96 * 64);
        let mut video = shm_frame(96, 64, SurfaceGeometry::default(), &[], true);
        video.generation = u64::from(i);
        video.pixels = tessera_primitives::SurfaceBytes::Cpu(&back);
        let mut cover = shm_frame(96, 64, SurfaceGeometry::default(), &[], true);
        cover.id = 2;
        cover.pixels = tessera_primitives::SurfaceBytes::Cpu(&pixels);
        cover.opaque_region = Some(&islands);
        let mut frames = [video, cover];
        let damage = delta(&mut tracker, &frames, 1.0, size);
        let repaint = draw_two(&mut clipped, &device, &frames, &damage);
        partial |= matches!(repaint, FrameDamage::Area(ref regions) if regions.len() > 1);
        // Omit the opacity hint on the reference to exercise a single blended draw.
        frames[1].opaque_region = None;
        draw_two(&mut reference, &device, &frames, &FrameDamage::Full);
        let actual = clipped.pixels();
        let expected = reference.pixels();
        let mismatch = actual
            .iter()
            .zip(expected)
            .position(|(a, b)| a.abs_diff(b) > 1);
        assert_eq!(mismatch, None, "frame {i}");
    }
    assert!(partial);
}

#[test]
fn hidden_only_commit_is_visible_after_exposure_without_a_new_client_commit() {
    use tessera_primitives::Rect;
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let size = (100, 80);
    let mut target = OffscreenTarget::new(&device, size, 1.0, true);
    let mut tracker = ClientDamageTracker::default();
    let back = [0u8, 0, 0, 255].repeat(100 * 80);
    let mut changed = back.clone();
    let offset = 4 * (31 * 100 + 40);
    changed[offset + 2] = 255;
    let front = [80u8, 0, 0, 255].repeat(50 * 60);
    let mut video = shm_frame(100, 80, SurfaceGeometry::default(), &[], true);
    video.pixels = tessera_primitives::SurfaceBytes::Cpu(&back);
    let mut window = shm_frame(
        50,
        60,
        SurfaceGeometry {
            position: Point { x: 10, y: 10 },
            ..Default::default()
        },
        &[],
        true,
    );
    window.id = 2;
    window.pixels = tessera_primitives::SurfaceBytes::Cpu(&front);
    window.format_opaque = true;
    let mut frames = [video, window];
    let damage = delta(&mut tracker, &frames, 1.0, size);
    draw_two(&mut target, &device, &frames, &damage);
    let patch = [Rect::new(40, 31, 1, 1)];
    frames[0].generation += 1;
    frames[0].pixels = tessera_primitives::SurfaceBytes::Cpu(&changed);
    frames[0].damage = &patch;
    frames[0].damage_full = false;
    assert_eq!(delta(&mut tracker, &frames, 1.0, size), FrameDamage::None);
    frames[1].geometry.position.x = 50;
    let damage = delta(&mut tracker, &frames, 1.0, size);
    draw_two(&mut target, &device, &frames, &damage);
    let actual = target.pixels();
    assert_eq!(&actual[offset..offset + 4], &[255, 0, 0, 255]);
}

#[test]
fn preview_cover_requires_the_current_cached_opaque_root() {
    use tessera_primitives::{Rect, WindowId};
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let mut target = OffscreenTarget::new(&device, (32, 20), 1.0, true);
    let id = WindowId(3);
    let source = Rect::new(0, 0, 32, 20);
    let pixels = [255; 32 * 20 * 4];
    let mut client = shm_frame(32, 20, SurfaceGeometry::default(), &[], true);
    client.window = Some(id);
    client.pixels = tessera_primitives::SurfaceBytes::Cpu(&pixels);
    client.format_opaque = true;
    let covers = |renderer: &Renderer, frame: &SurfacePixels<'_>, rect| {
        let batch = PreviewSurfaces::new(&[1], std::slice::from_ref(frame), &[]);
        renderer.opaque_preview_root(&batch, id, rect)
    };
    assert!(!covers(&target.renderer, &client, source));
    target.draw_ordered(
        &device,
        &[1],
        std::slice::from_ref(&client),
        &FrameDamage::Full,
    );
    assert!(covers(&target.renderer, &client, source));
    assert!(!covers(&target.renderer, &client, Rect::new(1, 0, 32, 20)));
    client.format_opaque = false;
    assert!(!covers(&target.renderer, &client, source));
    client.format_opaque = true;
    client.generation += 1;
    assert!(!covers(&target.renderer, &client, source));
}
