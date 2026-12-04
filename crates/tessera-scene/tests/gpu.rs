//! GPU test for the reflected scene MVP push block (ADR-0282).
//!
//! Optics v0.0.98 made the shader module's reflected push block the source of
//! truth. The scene push carries the model-view-projection matrix as four
//! reflected `vec4` columns plus a parameter pointer. This test pins the
//! transform: a pure translation must move the mesh right, while the transposed
//! reading (what a naive "four rows as a matrix" reconstruction produces) leaves
//! the sampled pixels empty. Unlit and Phong both use the shared helper.

use std::ptr;

use optics_gfx::{ColorLoad, Device, Format, Surface, Target};
use tessera_scene::sys;

const W: u32 = 128;
const H: u32 = 128;

/// Render a full-height triangle after a +0.5 clip-space X translation and
/// return the surface pixels. `None` when no Vulkan device is available.
fn render_translated_triangle(kind: sys::tessera_scene_material_kind) -> Option<Vec<u8>> {
    let device = Device::new(true, &[], &[], 0).ok()?;
    let surface = Surface::offscreen(&device, W, H).expect("offscreen surface");
    let depth = Target::depth(&device, W, H, Format::D32Sfloat).expect("depth target");
    let color_format = surface.format();

    // One triangle covering the lower-right half of clip space: (-1,-1),
    // (1,-1), (1,1). A point at clip x = 0.3 is covered for |y| <= 0.3.
    let vertices = [
        sys::tessera_scene_vertex {
            position: [-1.0, -1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
        },
        sys::tessera_scene_vertex {
            position: [1.0, -1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [1.0, 0.0],
        },
        sys::tessera_scene_vertex {
            position: [1.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [1.0, 1.0],
        },
    ];
    let mesh_desc = sys::tessera_scene_mesh_desc {
        type_: sys::tessera_scene_struct_type::TESSERA_SCENE_TYPE_MESH_DESC,
        next: ptr::null(),
        vertices: vertices.as_ptr(),
        vertex_count: vertices.len() as u32,
        indices: ptr::null(),
        index_count: 0,
    };
    let mut mesh = ptr::null_mut();
    let rc = unsafe { sys::tessera_scene_mesh_create(device.as_raw(), &mesh_desc, &mut mesh) };
    assert_eq!(rc, sys::optics_gfx_result::OPTICS_GFX_OK, "mesh create");

    let surface_desc = sys::tessera_scene_material_surface_desc {
        type_: sys::tessera_scene_struct_type::TESSERA_SCENE_TYPE_MATERIAL_SURFACE_DESC,
        next: ptr::null(),
        base_color_image: ptr::null_mut(),
        base_color_sampler: ptr::null_mut(),
        uv_offset: sys::optics_gfx_vec2 { x: 0.0, y: 0.0 },
        uv_scale: sys::optics_gfx_vec2 { x: 1.0, y: 1.0 },
        uv_rotation: 0.0,
        alpha_mode: sys::tessera_scene_material_alpha_mode::TESSERA_SCENE_MATERIAL_ALPHA_OPAQUE,
        alpha_cutoff: 0.5,
        double_sided: true,
    };
    let material_desc = sys::tessera_scene_material_desc {
        type_: sys::tessera_scene_struct_type::TESSERA_SCENE_TYPE_MATERIAL_DESC,
        next: (&surface_desc as *const sys::tessera_scene_material_surface_desc).cast(),
        kind,
        base_color: sys::optics_gfx_vec4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        color_format: color_format.as_raw(),
        depth_format: Format::D32Sfloat.as_raw(),
        shininess: 0.0,
        specular: 0.0,
    };
    let mut material = ptr::null_mut();
    let rc = unsafe {
        sys::tessera_scene_material_create(device.as_raw(), &material_desc, &mut material)
    };
    assert_eq!(rc, sys::optics_gfx_result::OPTICS_GFX_OK, "material create");

    let identity = sys::optics_gfx_mat4 {
        m: [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ],
    };
    // Column-major +0.5 X translation, the same layout optics_gfx_mat4 uses.
    let world = sys::optics_gfx_mat4 {
        m: [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.5, 0.0, 0.0, 1.0,
        ],
    };
    let camera = sys::tessera_scene_camera {
        view: identity,
        projection: identity,
    };

    // Ambient 1.0 keeps the unlit and Phong checks byte-comparable: both must
    // paint the red base colour where the transformed triangle covers.
    let light = sys::tessera_scene_light {
        direction: sys::optics_gfx_vec3 {
            x: 0.0,
            y: 0.0,
            z: -1.0,
        },
        color: sys::optics_gfx_vec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        ambient: 1.0,
    };
    let light_ptr = if kind == sys::tessera_scene_material_kind::TESSERA_SCENE_MATERIAL_PHONG {
        &light as *const sys::tessera_scene_light
    } else {
        ptr::null()
    };

    let mut frame = surface.begin_frame().expect("frame");
    let pass = frame
        .begin_render_pass(&depth, ColorLoad::Clear([0.0, 0.0, 0.0, 1.0]))
        .expect("render pass");
    let opts = sys::tessera_scene_draw_mesh_opts {
        camera: &camera,
        world,
        mesh,
        material,
        light: light_ptr,
        joint_matrices: ptr::null(),
        joint_count: 0,
    };
    unsafe { sys::tessera_scene_draw_mesh(pass.as_raw(), &opts) };
    pass.end();
    frame.submit().expect("submit").present().expect("present");

    unsafe {
        sys::tessera_scene_material_release(material);
        sys::tessera_scene_mesh_release(mesh);
    }

    let mut pixels = vec![0u8; (W * H * 4) as usize];
    surface.read_pixels(&mut pixels).expect("read pixels");
    Some(pixels)
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * W + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

/// Red-dominant regardless of whether the surface is RGBA or BGRA.
fn is_red(p: [u8; 4]) -> bool {
    let (a, b) = (p[0], p[2]);
    a.max(b) > 180 && a.min(b) < 60
}

fn is_black(p: [u8; 4]) -> bool {
    p[0] < 20 && p[1] < 20 && p[2] < 20
}

/// The reflected columns must transform exactly like the host matrix: the
/// +0.5 translation puts clip x = 0.8 inside the triangle at y = ±0.2. Reading
/// the four vectors as rows instead of columns would transpose the matrix and
/// map clip x = 0.8 outside (the rightmost point becomes 2/3).
fn assert_mvp_translation(kind: sys::tessera_scene_material_kind, label: &str) {
    let Some(pixels) = render_translated_triangle(kind) else {
        eprintln!("skipping {label}: no Vulkan device");
        return;
    };

    // Both Y conventions (Vulkan NDC is Y-down, but the test does not depend on
    // it): if either sample were transposed, both would be empty.
    for ndc_y in [-0.2_f32, 0.2] {
        let x = ((0.8_f32 * 0.5 + 0.5) * W as f32) as u32;
        let y = ((ndc_y * 0.5 + 0.5) * H as f32) as u32;
        let p = pixel(&pixels, x, y);
        assert!(
            is_red(p),
            "{label}: clip (0.8, {ndc_y}) should be inside the translated triangle, got {p:?}"
        );
    }

    let corner = pixel(&pixels, 6, 6);
    assert!(
        is_black(corner),
        "{label}: a corner outside the translated triangle must stay black, got {corner:?}"
    );
}

#[test]
fn unlit_mvp_translation_is_not_transposed() {
    assert_mvp_translation(
        sys::tessera_scene_material_kind::TESSERA_SCENE_MATERIAL_UNLIT,
        "unlit",
    );
}

#[test]
fn phong_mvp_translation_is_not_transposed() {
    assert_mvp_translation(
        sys::tessera_scene_material_kind::TESSERA_SCENE_MATERIAL_PHONG,
        "phong",
    );
}
