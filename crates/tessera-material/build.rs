//! Compile Tessera's vendored backdrop-material filters (ADR-0262) against the
//! Optics gfx public headers, generate their Rust bindings, and compile the
//! Slang filters through `optics-sc` in the build script (Optics ADR-0197 /
//! ADR-0199).
//!
//! The generated `.spv` and `.shader.h` are ordinary build artifacts under
//! `OUT_DIR`; the header embeds its bytecode and states the reflected push
//! block and module descriptor. Nothing shader-related is committed, and the
//! build fails loudly if `slangc` or `spirv-val` is unavailable.

use std::path::{Path, PathBuf};

use optics_build::{
    ShaderCompile, ShaderStage, bindgen, compile_shader, shader_dir, write_bindings,
};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let include = manifest.join("csrc/include");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=wrapper.h");
    for var in [
        "OPTICS_SOURCE_DIR",
        "OPTICS_BUILD_DIR",
        "OPTICS_SHADER_DIR",
        "OPTICS_SC",
        "OPTICS_SLANGC",
        "OPTICS_SPIRV_VAL",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    compile_shaders(&out_dir);

    let include_dirs = gfx_include_dirs();

    let mut build = cc::Build::new();
    build
        .std("c23")
        .warnings(true)
        .extra_warnings(true)
        .define("TESSERA_MATERIAL_BUILDING", "1")
        .define("TESSERA_MATERIAL_STATIC", "1")
        .flag("-fvisibility=hidden")
        .include(&include)
        .include(manifest.join("csrc/src"))
        // Generated shader headers live beside the .spv they #embed.
        .include(&out_dir);
    for dir in &include_dirs {
        build.include(dir);
    }
    for file in ["frosted.c", "liquid_glass.c", "material_frame.c"] {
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

    relay_gfx_rpaths();
}

/// Let this crate's own test binaries load the gfx shared library in the
/// dynamic development link mode (`OPTICS_DYNAMIC=1`); static builds publish
/// no rpaths and this is a no-op.
/// Compile every material shader through `optics-sc` into `OUT_DIR`.
///
/// The tool and the `optics-gfx-shaders` contract are discovered through
/// `optics-build`, so an installed Optics and a Meson build tree are consumed
/// identically. The 16F variants are separate artifacts selected by the host's
/// storage class at runtime, never by file name.
fn compile_shaders(out_dir: &Path) {
    let gfx_shader_dir = shader_dir();
    let gfx_include = gfx_shader_dir
        .ancestors()
        .nth(3)
        .expect("optics-gfx-shaders shaderdir has an include root")
        .to_path_buf();
    let shaders_dir = PathBuf::from("shaders");
    let includes = [shaders_dir, gfx_include];
    let debug = std::env::var("PROFILE").as_deref() == Ok("debug");

    let shaders = [
        (
            "liquid_glass.comp",
            "liquid_glass.comp",
            ShaderStage::Compute,
            false,
        ),
        (
            "liquid_glass.comp",
            "liquid_glass_16f.comp",
            ShaderStage::Compute,
            true,
        ),
        ("frosted.comp", "frosted.comp", ShaderStage::Compute, false),
        (
            "frosted.comp",
            "frosted_16f.comp",
            ShaderStage::Compute,
            true,
        ),
        (
            "storage_clear.comp",
            "storage_clear.comp",
            ShaderStage::Compute,
            false,
        ),
        (
            "storage_clear.comp",
            "storage_clear_16f.comp",
            ShaderStage::Compute,
            true,
        ),
        (
            "backdrop_stats.comp",
            "backdrop_stats.comp",
            ShaderStage::Compute,
            false,
        ),
    ];
    for (source_stem, name, stage, is16f) in shaders {
        let source = Path::new("shaders").join(format!("{source_stem}.slang"));
        let defines: &[&str] = if is16f {
            &["TESSERA_MATERIAL_STORAGE_RGBA16F"]
        } else {
            &[]
        };
        compile_shader(&ShaderCompile {
            source: &source,
            stage,
            name,
            out_dir,
            includes: &includes,
            defines,
            debug,
            ..ShaderCompile::default()
        })
        .unwrap_or_else(|error| panic!("compiling {name}: {error}"));
    }
}

fn relay_gfx_rpaths() {
    let Ok(rpaths) = std::env::var("DEP_OPTICS_GFX_RPATHS") else {
        return;
    };
    let dirs: Vec<&str> = rpaths.split(';').filter(|dir| !dir.is_empty()).collect();
    if dirs.is_empty() {
        return;
    }
    println!("cargo:rustc-link-arg=-Wl,--disable-new-dtags");
    for dir in dirs {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
    }
}

/// Include directories for the Optics gfx public headers and Vulkan.
///
/// Linking is owned by `optics-gfx-sys`; this only finds headers. A linked
/// development worktree points `OPTICS_SOURCE_DIR` at the sibling checkout
/// (`.cargo/optics-local.toml`); otherwise the installed `optics-gfx`
/// pkg-config package (or a Meson build tree named by `OPTICS_BUILD_DIR`)
/// supplies them.
fn gfx_include_dirs() -> Vec<PathBuf> {
    for var in ["OPTICS_SOURCE_DIR", "OPTICS_BUILD_DIR", "PKG_CONFIG_PATH"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let mut dirs = Vec::new();
    if let Some(root) = std::env::var_os("OPTICS_SOURCE_DIR").map(PathBuf::from) {
        let include = root.join("libs/gfx/include");
        if include.join("optics/gfx/core.h").exists() {
            dirs.push(include);
        }
    }
    if dirs.is_empty() {
        if let Some(build) = std::env::var_os("OPTICS_BUILD_DIR").map(PathBuf::from) {
            let uninstalled = build.join("meson-uninstalled");
            let path = std::env::var_os("PKG_CONFIG_PATH").unwrap_or_default();
            let mut paths = vec![uninstalled];
            paths.extend(std::env::split_paths(&path));
            // SAFETY: build scripts are single-threaded at this point.
            unsafe {
                std::env::set_var(
                    "PKG_CONFIG_PATH",
                    std::env::join_paths(paths).expect("PKG_CONFIG_PATH"),
                );
            }
        }
        let gfx = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe("optics-gfx")
            .unwrap_or_else(|err| panic!("the Optics gfx headers are required: {err}"));
        dirs.extend(gfx.include_paths);
    }
    if let Ok(vulkan) = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("vulkan")
    {
        dirs.extend(vulkan.include_paths);
    }
    dirs
}
