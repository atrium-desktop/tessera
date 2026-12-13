//! Exercise the real canvas and per-image repair ledger with a changing
//! background, as well as the pure region tests in presentation::damage.
use super::*;
use crate::presentation::{
    ClientDamageTracker, DesktopOcclusion, FrameDamage, SurfaceDamageFrame, frame_damage_scope,
};
use tessera_primitives::{Point, SurfaceGeometry};

struct Target {
    renderer: Renderer,
    canvas: optics_gfx::Canvas,
    surface: optics_gfx::Surface,
    size: (u32, u32),
}

impl Target {
    fn new(device: &optics_gfx::Device, size: (u32, u32), scale: f32, readback: bool) -> Self {
        let make_surface = if readback {
            optics_gfx::Surface::offscreen_readback
        } else {
            optics_gfx::Surface::offscreen
        };
        let surface = make_surface(device, size.0, size.1).unwrap();
        let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
        canvas.set_scale(scale);
        Self {
            renderer: Renderer::new(),
            canvas,
            surface,
            size,
        }
    }

    fn draw(
        &mut self,
        device: &optics_gfx::Device,
        frames: &[SurfacePixels<'_>],
        damage: &FrameDamage,
    ) -> FrameDamage {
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
            .draw_surfaces_ordered(device, &session, &[1, 2], frames, &[]);
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
        repaint
    }

    fn pixels(&self) -> Vec<u8> {
        let mut pixels = vec![0; (self.size.0 * self.size.1 * 4) as usize];
        self.surface.read_pixels(&mut pixels).unwrap();
        pixels
    }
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
    let mut clipped = Target::new(&device, size, scale, true);
    let mut reference = Target::new(&device, size, scale, true);
    let mut tracker = ClientDamageTracker::default();
    let front = [35u8, 170, 205, 255].repeat(49 * 37);
    let mut partial = false;
    for i in 1..=18 {
        let back = [i as u8 * 12, 0, 24, 255].repeat(80 * 60);
        let mut video = shm_frame(80, 60, SurfaceGeometry::default(), &[], true);
        video.generation = i;
        video.pixels = &back;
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
        window.pixels = &front;
        window.format_opaque = true;
        let frames = [video, window];
        let damage = delta(&mut tracker, &frames, scale, size);
        let repaint = clipped.draw(&device, &frames, &damage);
        partial |= matches!(repaint,FrameDamage::Area(ref rects) if rects.len()>=4);
        reference.draw(&device, &frames, &FrameDamage::Full);
        let actual = clipped.pixels();
        let expected = reference.pixels();
        let difference = actual.iter().zip(&expected).position(|(a, b)| a != b);
        assert_eq!(difference, None, "frame {i}, repaint {repaint:?}");
    }
    assert!(partial, "test must exercise an actual partial repair");
}

/// Compare identical cached blits on the same queue. Excludes decode, upload,
/// readback and KMS. Keep timing out of CI pass/fail criteria.
#[test]
#[ignore = "manual GPU workload"]
fn measure_covered_video_composition() {
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let size = (3072, 1920);
    let mut target = Target::new(&device, size, 2.0, false);
    let back = [110u8, 60, 50, 255].repeat(3072 * 1920);
    let front = [35u8, 170, 205, 255].repeat(2934 * 1794);
    let mut video = shm_frame(
        3072,
        1920,
        SurfaceGeometry {
            buffer_scale: 2,
            ..Default::default()
        },
        &[],
        true,
    );
    video.pixels = &back;
    let mut window = shm_frame(
        2934,
        1794,
        SurfaceGeometry {
            position: Point { x: 29, y: 26 },
            buffer_scale: 2,
            ..Default::default()
        },
        &[],
        true,
    );
    window.id = 2;
    window.pixels = &front;
    let declared = [tessera_primitives::Rect::new(0, 0, i32::MAX, i32::MAX)];
    window.opaque_region = Some(&declared);
    let mut frames = [video, window];
    let mut tracker = ClientDamageTracker::default();
    let _ = delta(&mut tracker, &frames, 2.0, size);
    frames[0].generation += 1;
    let partial = delta(&mut tracker, &frames, 2.0, size);
    let full = FrameDamage::from_rects(vec![tessera_primitives::Rect::new(0, 0, 3072, 1920)]);
    let mut samples = Vec::new();
    let full_area = u64::from(size.0) * u64::from(size.1);
    let visible_area = full_area - 2934 * 1794;
    for (label, damage) in [
        ("full", &full),
        ("covered", &partial),
        ("covered", &partial),
        ("full", &full),
    ] {
        for _ in 0..12 {
            target.draw(&device, &frames, damage);
        }
        device.wait_idle();
        let start = std::time::Instant::now();
        let mut pixels = 0u64;
        for _ in 0..80 {
            let scope = target.draw(&device, &frames, damage);
            pixels += match scope {
                FrameDamage::Full => u64::from(size.0) * u64::from(size.1),
                FrameDamage::Area(rects) => {
                    rects.iter().map(|r| (r.size.w * r.size.h) as u64).sum()
                }
                FrameDamage::None => panic!("missing repaint"),
            };
        }
        device.wait_idle();
        let ms = start.elapsed().as_secs_f64() * 1000.0 / 80.0;
        let area = pixels / 80;
        eprintln!("{area} px/frame, {ms:.3} ms/frame");
        // Area is deterministic. Wall time varies with the device and power state.
        if label == "full" {
            assert_eq!(pixels, full_area * 80);
        } else {
            // Conservative edge padding can enlarge the exposed strips.
            assert!((visible_area * 80..full_area * 80).contains(&pixels));
        }
        samples.push((label, area, ms));
    }
    if let Some(path) = std::env::var_os("TESSERA_OFFSCREEN_CSV") {
        use std::io::Write;
        let mut file = std::fs::File::create_new(path).unwrap();
        writeln!(file, "scope,pixels_per_frame,ms_per_frame").unwrap();
        for (label, area, ms) in samples {
            writeln!(file, "{label},{area},{ms:.6}").unwrap();
        }
    }
}

#[test]
fn raw_texture_transforms_match_upright_pixels_including_crop_and_clip() {
    use tessera_primitives::{Rect, Size};
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let mut transformed = Target::new(&device, (32, 32), 1.0, true);
    let mut reference = Target::new(&device, (32, 32), 1.0, true);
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
            raw.pixels = &pixels;
            raw.generation = 1 + i as u64;
            let mut expected = shm_frame(w, h, geometry, &[], true);
            expected.pixels = &upright;
            expected.generation = raw.generation;
            transformed.draw(&device, &[raw], &FrameDamage::Full);
            reference.draw(&device, &[expected], &FrameDamage::Full);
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
    let mut clipped = Target::new(&device, size, 1.0, true);
    let mut reference = Target::new(&device, size, 1.0, true);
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
        video.pixels = &back;
        let mut cover = shm_frame(96, 64, SurfaceGeometry::default(), &[], true);
        cover.id = 2;
        cover.pixels = &pixels;
        cover.opaque_region = Some(&islands);
        let mut frames = [video, cover];
        let damage = delta(&mut tracker, &frames, 1.0, size);
        let repaint = clipped.draw(&device, &frames, &damage);
        partial |= matches!(repaint, FrameDamage::Area(ref regions) if regions.len() > 1);
        // Omit the opacity hint on the reference to exercise a single blended draw.
        frames[1].opaque_region = None;
        reference.draw(&device, &frames, &FrameDamage::Full);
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
    let mut target = Target::new(&device, size, 1.0, true);
    let mut tracker = ClientDamageTracker::default();
    let back = [0u8, 0, 0, 255].repeat(100 * 80);
    let mut changed = back.clone();
    let offset = 4 * (31 * 100 + 40);
    changed[offset + 2] = 255;
    let front = [80u8, 0, 0, 255].repeat(50 * 60);
    let mut video = shm_frame(100, 80, SurfaceGeometry::default(), &[], true);
    video.pixels = &back;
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
    window.pixels = &front;
    window.format_opaque = true;
    let mut frames = [video, window];
    let damage = delta(&mut tracker, &frames, 1.0, size);
    target.draw(&device, &frames, &damage);
    let patch = [Rect::new(40, 31, 1, 1)];
    frames[0].generation += 1;
    frames[0].pixels = &changed;
    frames[0].damage = &patch;
    frames[0].damage_full = false;
    assert_eq!(delta(&mut tracker, &frames, 1.0, size), FrameDamage::None);
    frames[1].geometry.position.x = 50;
    let damage = delta(&mut tracker, &frames, 1.0, size);
    target.draw(&device, &frames, &damage);
    let actual = target.pixels();
    assert_eq!(&actual[offset..offset + 4], &[255, 0, 0, 255]);
}
