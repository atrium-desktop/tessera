# tessera-material

`tessera-material` draws the frosted and liquid-glass chrome materials
(ADR-0253) on the Optics gfx public effect runtime. Optics carried these as
`optics-material` until Optics ADR-0174; Tessera owns them since ADR-0262.

## Responsibilities

- `FrostedFilter`: a non-distorting blurred, tinted body over a backdrop capture.
- `LiquidGlassFilter`: an analytic convex-lens body with rim refraction,
  highlights and per-group backdrop statistics.
- `WorkspaceGlowFilter`: minimalist cool-white perimeter glow over disjoint
  border strips for active workspace agent sessions (ADR-0315).
- Each backdrop filter writes a slab-sized output image that the caller places
  under chrome; the slab is transparent outside its bodies.

## Layout

- `csrc/src/` and `csrc/include/`: the C filters and headers, built with `cc` against the Optics gfx public headers.
- `shaders/`: Slang compute sources built on `<optics/gfx/shader_abi.h>`.
  `build.rs` compiles them with `slangc` into validated Vulkan 1.3 `.spv`
  files under `OUT_DIR`, which `material_frame.c` embeds via C23 `#embed`.
  Nothing shader-related is committed.
- `src/lib.rs`: the safe Rust API and bindgen FFI (`sys`).

## Boundaries

- Only Optics public headers; GPU objects are refcounted gfx objects
  (`[INV-GFX-EXT-01]`, `[INV-GFX-EXT-02]`).
- Policy (which material, sigma, tint) belongs to the compositor runtime
  (`crates/tessera/src/runtime/backdrop.rs`).
