---
id: ADR-0282
title: "Optics v0.0.98 shader modules own every Tessera pipeline and push block"
status: accepted
date: 2026-12-04
scope: gfx/material, gfx/scene, shell/control-center, settings, build/ci, docs
superseded_by: null
negative_knowledge: true
---

# 0282. Optics v0.0.98 Shader Modules Own Every Tessera Pipeline and Push Block

- Status: Accepted
- Date: 2026-12-04
- Deciders: Tessera Maintainers
- Amends: [ADR-0262](0262-tessera-owns-backdrop-materials-scene-runtime-and-chrome-glyphs.md)

---

## Context and Problem Statement

Optics v0.0.98 makes a validated shader module the only way to build a gfx
pipeline (Optics ADR-0197). A pipeline descriptor no longer takes SPIR-V words,
an entry point and a hand-counted push extent; it takes an
`optics_gfx_shader_module` whose bytecode, stage, push extent, workgroup and
storage-image format were reflected at build time by `optics-sc`.

Tessera had kept the pre-module shape in the two crates it owns that compile
shaders. Each embedded `.spv` files with native `#embed`, restated every push
block as a hand-written C struct, and passed `sizeof(struct)` as
`push_constant_bytes`. That is exactly the duplication Optics removed:

```c
/* before: tessera-material */
alignas(uint32_t) static const unsigned char frosted_spv[] = {
#embed "frosted.comp.spv"
};
pdesc.spirv = (const uint32_t *)blob->bytes;
pdesc.spirv_word_count = blob->size / sizeof(uint32_t);
pdesc.entry_point = "main";
pdesc.push_constant_bytes = opts->push_constant_bytes;
```

The v0.0.98 build fails at the descriptor field, but fixing only the call site
would preserve the defect: the host and the shader would still describe one
push block twice, and nothing would catch a format variant attached to the
wrong output until a black frame.

Two facts about Tessera's shaders matter for the migration:

- `liquid_glass.comp` carries two device addresses and 36 push fields. The tool
  reflects pointers as `uint64_t` and supports at most 32 push fields, so the
  block had to be expressed as two pointers instead of four `lo`/`hi` words,
  one `float2 light` (then removed as dead), and no reserved word.
- `scene_*.vert/frag` carried a `float4x4` in the push block. The tool refuses
  a matrix because its C layout is not unambiguous across compilers and
  backends; four `float4` columns are the same 64 bytes and reflect exactly.

## Decision Drivers

- **One description of a shader-visible contract.** A push offset, extent or
  storage format must exist once, in the shader, and reach C by reflection.
- **Fail at the earliest layer.** A stale artifact, a wrong stage, an
  oversized push block, a mismatched storage variant or a contract-ABI drift
  must be a build or registration error, not a debugged frame.
- **The build compiles from source.** `build.rs` invokes `optics-sc` for every
  `.slang` source into `OUT_DIR`, so a stale committed artifact cannot exist and
  the compiler/contract/validator are the same release the build links.
- **The artifact is reviewable.** A generated header records its source, ABI,
  content hash and every field offset; the build log names the artifact and the
  toolchain. Reproducibility is the release toolchain's job (the same Slang
  release that CI installs), not a checked-in binary.
- **Adopt a release completely.** A version bump that leaves the old pipeline
  shape behind is not an adoption; it is a second dialect.

## Considered Options

- **Keep hand-written push structs and modules built from raw facts.** It would
  compile, but it defeats reflection: the C layout would still be a second
  source of truth, and every new field would be a two-file edit with no
  compiler check that they agree.
- **Teach Tessera's shaders to fit the reflection rules.** Chosen. Pointers
  replace split addresses; a matrix becomes four reflected columns; dead policy
  fields leave the block. The shader and its C consumer become simpler.
- **Use `--no-push-struct` for every Tessera shader.** The flag exists for a
  genuinely shared hand-owned block (Optics' canvas union), but it still
  reflects the extent and still rejects a block over the field limit. Using it
  everywhere would discard the offsets the migration is meant to gain.
- **Keep the committed artifact + `--check` workflow.** It worked, but it made
  the generated header a second repository object to keep honest and required a
  separate freshness gate. `optics_build::compile_shader` now owns the same
  toolchain invocation inside the build script, so the artifact cannot drift.
- **Vendor `optics-sc` into Tessera.** It is part of the Optics release and is
  installed in CI already; a second copy would be a second contract.

## Decision Outcome

Chosen option: "Teach Tessera's shaders to fit the reflection rules", because it
removes the duplicated contract instead of moving it.

### 1. The build script compiles every artifact

`tessera-material` and `tessera-scene` call
`optics_build::compile_shader` for each of their thirteen artifacts: seven
material programs (three filters plus their rgba16f variants, and the stats
pass) and six scene programs. The helper owns the `optics-sc` invocation,
discovers the `optics-gfx-shaders` contract through pkg-config (or a Meson build
tree / `OPTICS_SHADER_DIR`), and writes into `OUT_DIR`:

- the `.spv` that the generated header `#embed`s;
- a `.shader.h` that states the contract ABI, stage, push extent, workgroup,
  storage format, content hash, reflected vertex inputs and colour-output count;
- `<STEM>_MODULE_DESC`, a ready-made module descriptor;
- the reflected push block with `static_assert`s on every offset.

`build.rs` only adds `OUT_DIR` to the C include path; there is no `spv/`
directory and no `scripts/compile-shaders.sh`. A Cargo build therefore needs
`optics-sc`, `slangc` and `spirv-val` on the build machine, and the CI image
installs the same Slang release as the Optics build. A compiler that cannot find
the tool fails with the tool's own diagnostic, before a C file is compiled.

### 2. Pipelines take modules, not byte arrays

`tessera-material` stores a `tessera_material__pipeline` pair
(`optics_gfx_compute_pipeline *` plus the `optics_gfx_shader_module *` it was
built from). The module is retained because the material's deferred pass names
it; the pipeline holds its own reference independently. Create/release are one
function pair, so the failure path cannot leak a module or leave a half-built
pipeline.

`tessera-scene` creates the vertex and fragment modules for the selected
variant, builds the graphics pipeline, and drops both module references
immediately: the pipeline retains them. Its host push type is the generated
unlit-vertex struct, with compile-time size equality asserted against all six
artifacts, so one host initialiser is valid for every pair.

The generated module descriptors also carry the vertex shader's reflected
input list and the fragment shader's colour-output count. gfx compares the
pipeline's `vertex_binding` with those inputs (location and component count,
both directions) and requires exactly one colour output from the fragment
stage, so `tessera-scene`'s three-attribute binding and its one-target fragment
pair are proven instead of trusted. The artifacts are built against the same
Optics release that supplies the gfx headers, so the fields are unconditional;
there is no cross-release artifact to keep compatible.

### 3. Deferred passes state their shader

`tessera_material_deferred_pass.module` is passed to
`optics_gfx_frame_register_pass`. gfx now checks the output image's format
against the module's reflected storage format at registration, so the rgba8 and
rgba16f variants cannot silently swap. The pass names the material module when
one exists and the clear module for a clear-only submission.

### 4. UI surface adopted where the product needs it

- The Settings search field carries its glyph inside the field
  (`TextEditOpts::leading_icon`), so the caret, selection and hit-testing start
  after it instead of being placed next to a separate icon.
- The Control Center portrait is drawn with `image_rounded` at half its box,
  matching the circular disc beneath it instead of painting a square image
  over a round surface.

### 5. Literal themes are an improvement, not a regression

Optics v0.0.98 no longer rewrites zero theme colours (`transparent` is a
value), and a field's fill is its `bg` atom or the sunken well. Tessera's lock
theme already set `bg = transparent` to let the session background show
through; that intent now takes effect. Tessera builds every theme from an
Optics preset before overriding, so no call site depended on zero-fill.

## Consequences

### Positive

- A push field added in Slang is one edit; the C struct, its offsets and the
  pipeline push range follow from the generated header.
- A storage-format mismatch is `OPTICS_GFX_ERROR_FORMAT_MISMATCH` at
  registration, not a black frame.
- A stale or missing shader artifact is impossible: the build compiles the
  source it is about to use.
- The shader sources are simpler: two pointer fields replace four split words,
  and a matrix is four columns the tool can describe.

### Negative

- A Cargo build now requires `optics-sc`, `slangc` and `spirv-val`; a
  contributor who only changes Rust still pays the shader compile (seconds) and
  must have the tools installed. This is the price of removing the committed
  artifact and its freshness gate.
- A push block may not exceed 32 reflected fields. The guard is deliberate;
  a future material that crosses it must move a payload into a storage buffer,
  as this one already does for per-body state.
- The generated header is an `OUT_DIR` build product, so it is not inspectable
  in the source tree. The build log names each artifact, and `optics-sc` writes
  a JSON sidecar beside it for a failed or captured build.

### Neutral

- `optics-gfx`'s `SurfaceColorOptions::offscreen_formats` temporary-`Vec` bug
  was fixed in Optics `v0.0.99`, with a Valgrind-verified regression test;
  `SdrDeepColor` is safe against the current pin.
- The vertex-input/colour-output shader contract and
  `optics_build::compile_shader` are part of the same `v0.0.99` release.

## Verification

- `cargo check --workspace --all-targets`
- `cargo test -p tessera-material -p tessera-scene` (includes the Vulkan
  material GPU tests, the rgba16f variants, and the scene MVP transform tests)
- `cargo clippy --workspace --all-targets -- -D warnings`
- A release build (`cargo build --release` for the native crates) proves the
  `OUT_DIR` artifacts are self-contained; no `spv/` directory exists to go
  stale.
