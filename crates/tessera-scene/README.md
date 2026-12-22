# tessera-scene

`tessera-scene` loads glTF 2.0 / VRM assets and draws them with a depth-tested
mesh renderer on the Optics gfx public RHI. It backs 3D model wallpapers
(`tessera-wallpaper`) and VRM persona portraits (`tessera-avatar`). Optics
carried this as `optics-scene` plus the gfx scene core until Optics ADR-0174;
Tessera owns it since ADR-0262.

## Responsibilities

- Parse binary glTF (`.glb`): indexed primitives, TRS node tree, skins,
  base-colour textures (decoded by the caller), and glTF animation.
- Retarget VRM Animation 1.0 clips onto VRM 0.x and 1.0 humanoid rigs.
- Draw Unlit and Blinn-Phong materials, static or GPU-skinned, with glTF
  opaque, mask and blend alpha modes, into an `optics_gfx::RenderPass`.

## Layout

- `csrc/src/` and `csrc/include/`: the C runtime (`json.c`, `glb.c`, `animation.c`, `scene_graph.c`), headers, and renderer (`render.c`), built with `cc`.
- `shaders/`: Slang sources built on `<optics/gfx/shader_abi.h>`. `build.rs`
  compiles them with `slangc` into validated Vulkan 1.3 `.spv` files under
  `OUT_DIR`, which `render.c` embeds via C23 `#embed`. Nothing shader-related
  is committed.
- `src/`: the safe Rust API (`Scene`, `Animation`, `Camera`, `Material`,
  `SceneLight`) and bindgen FFI (`sys`).

## Boundaries

- Meshes are `optics_gfx_buffer` objects and materials own
  `optics_gfx_graphics_pipeline` objects, so the gfx retire queue destroys them
  only after in-flight frames finish (`[INV-GFX-EXT-02]`).
- No image codecs: callers pass a decoder to
  `Scene::from_glb_with_materials_and_decoder`.
