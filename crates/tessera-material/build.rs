//! Compile Tessera's vendored backdrop-material filters (ADR-0262) against the
//! Optics gfx public headers, generate their Rust bindings, and compile the
//! Slang filters directly to validated Vulkan 1.3 SPIR-V in `OUT_DIR` (Optics
//! ADR-0210).
//!
//! Nothing shader-related is committed, and the build fails loudly if `slangc`
//! or `spirv-val` is unavailable.

mod gfx_headers;
mod shader_compile;

use std::path::{Path, PathBuf};

use optics_build::{bindgen, write_bindings};
use shader_compile::{ShaderStage, SlangArtifact, compile_slang_batch};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let include = manifest.join("csrc/include");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=shaders");
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=gfx_headers.rs");
    println!("cargo:rerun-if-changed=shader_compile.rs");
    for var in [
        "OPTICS_SOURCE_DIR",
        "OPTICS_BUILD_DIR",
        "OPTICS_PREBUILT_DIR",
        "PKG_CONFIG_PATH",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    let include_dirs = gfx_headers::gfx_include_dirs();
    compile_shaders(&out_dir, &include_dirs);

    let mut build = cc::Build::new();
    build
        .std("c23")
        .warnings(true)
        .extra_warnings(true)
        .define("TESSERA_MATERIAL_BUILDING", "1")
        .define("TESSERA_MATERIAL_STATIC", "1")
        .flag("-fvisibility=hidden")
        .flag(format!("--embed-dir={}", out_dir.display()))
        .include(&include)
        .include(manifest.join("csrc/src"));
    for dir in &include_dirs {
        build.include(dir);
    }
    for file in [
        "frosted.c",
        "liquid_glass.c",
        "material_frame.c",
        "workspace_glow.c",
    ] {
        build.file(manifest.join("csrc/src").join(file));
    }
    build.compile("tessera_material");
    println!("cargo:rustc-link-lib=m");

    // The same bindgen conventions the Optics -sys crates use.
    let bindings = bindgen::Builder::default()
        .rust_edition(bindgen::RustEdition::Edition2024)
        .header("wrapper.h")
        .clang_args(
            include_dirs
                .iter()
                .map(|dir| format!("-I{}", dir.display())),
        )
        .clang_arg("-std=c23")
        .default_enum_style(bindgen::EnumVariation::Rust {
            non_exhaustive: false,
        })
        .derive_default(true)
        .derive_debug(true)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .clang_arg(format!("-I{}", include.display()))
        .allowlist_function("tessera_material_.*")
        .allowlist_type("tessera_material_.*")
        .allowlist_var("TESSERA_MATERIAL_.*")
        .blocklist_type("optics_gfx_.*")
        .blocklist_function("optics_gfx_.*")
        .blocklist_var("OPTICS_GFX_.*")
        .blocklist_type("Vk.*")
        .layout_tests(true)
        .generate()
        .expect("bindgen failed to generate tessera-material bindings");
    write_bindings(&bindings);

    optics_build::relay_rpaths(&["DEP_OPTICS_GFX_RPATHS"], false);
}

/// Compile every material shader with `slangc` into validated Vulkan 1.3 SPIR-V
/// under `OUT_DIR`. The 16F variants are separate artifacts selected by the
/// host's storage class at runtime.
fn compile_shaders(out_dir: &Path, gfx_include_dirs: &[PathBuf]) {
    let mut includes = vec![PathBuf::from("shaders")];
    includes.extend(gfx_include_dirs.iter().cloned());

    let shaders = [
        ("liquid_glass.comp.slang", "liquid_glass.comp", false),
        ("liquid_glass.comp.slang", "liquid_glass_16f.comp", true),
        ("frosted.comp.slang", "frosted.comp", false),
        ("frosted.comp.slang", "frosted_16f.comp", true),
        ("storage_clear.comp.slang", "storage_clear.comp", false),
        ("storage_clear.comp.slang", "storage_clear_16f.comp", true),
        ("backdrop_stats.comp.slang", "backdrop_stats.comp", false),
        ("workspace_glow.comp.slang", "workspace_glow.comp", false),
    ];
    let paths: Vec<PathBuf> = shaders
        .iter()
        .map(|(file, _, _)| Path::new("shaders").join(file))
        .collect();
    let artifacts: Vec<SlangArtifact<'_>> = shaders
        .iter()
        .zip(&paths)
        .map(|(&(_, output_name, is16f), source)| SlangArtifact {
            source: source.as_path(),
            output_name,
            stage: ShaderStage::Compute,
            defines: if is16f {
                &["TESSERA_MATERIAL_STORAGE_RGBA16F"]
            } else {
                &[]
            },
        })
        .collect();

    compile_slang_batch(out_dir, &includes, &artifacts);
}
