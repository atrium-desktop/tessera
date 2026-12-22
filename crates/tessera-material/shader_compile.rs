//! Shared Slang-to-SPIR-V build-script compiler for Tessera's native GPU crates
//! (`tessera-material`, `tessera-scene`).
//!
//! Optics v0.0.116 (Optics ADR-0210) retired `optics-sc` and established a pure
//! Vulkan 1.3 SPIR-V boundary with `<optics/gfx/shader_abi.h>` as the single
//! published shader-visible ABI header. Each native crate compiles its own
//! `.slang` sources directly with `slangc` into `OUT_DIR` and validates every
//! module with `spirv-val --target-env vulkan1.3`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Shader stage passed to `slangc -stage`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ShaderStage {
    #[allow(dead_code)]
    Compute,
    #[allow(dead_code)]
    Vertex,
    #[allow(dead_code)]
    Fragment,
}

impl ShaderStage {
    fn as_slang_arg(self) -> &'static str {
        match self {
            Self::Compute => "compute",
            Self::Vertex => "vertex",
            Self::Fragment => "fragment",
        }
    }
}

/// Specification for one `.slang` -> `.spv` build artifact.
pub(crate) struct SlangArtifact<'a> {
    pub source: &'a Path,
    pub output_name: &'a str,
    pub stage: ShaderStage,
    pub defines: &'a [&'a str],
}

fn find_tool(env_var: &str, default_name: &str) -> PathBuf {
    println!("cargo:rerun-if-env-changed={env_var}");
    if let Some(path) = std::env::var_os(env_var).filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    PathBuf::from(default_name)
}

/// Compile a batch of Slang shaders to validated Vulkan 1.3 SPIR-V in `out_dir`.
pub(crate) fn compile_slang_batch(
    out_dir: &Path,
    includes: &[PathBuf],
    artifacts: &[SlangArtifact<'_>],
) {
    let slangc = find_tool("SLANGC", "slangc");
    let spirv_val = find_tool("SPIRV_VAL", "spirv-val");
    let debug = std::env::var("PROFILE").as_deref() == Ok("debug");

    for dir in includes {
        let abi = dir.join("optics/gfx/shader_abi.h");
        if abi.is_file() {
            println!("cargo:rerun-if-changed={}", abi.display());
        }
    }

    for artifact in artifacts {
        let out_spv = out_dir.join(format!("{}.spv", artifact.output_name));
        let mut cmd = Command::new(&slangc);
        cmd.arg(artifact.source)
            .args(["-target", "spirv"])
            .args(["-profile", "spirv_1_6"])
            .arg("-Wno-41012")
            .args(["-entry", "main"])
            .args(["-stage", artifact.stage.as_slang_arg()]);
        if debug {
            cmd.arg("-g2");
        }
        for inc in includes {
            cmd.arg("-I").arg(inc);
        }
        for def in artifact.defines {
            cmd.arg(format!("-D{def}"));
        }
        cmd.arg("-o").arg(&out_spv);

        let output = cmd.output().unwrap_or_else(|err| {
            panic!(
                "failed to execute `{}` for {}: {err}\n\
                 Install `slangc` on PATH or set SLANGC=/path/to/slangc.",
                slangc.display(),
                artifact.output_name,
            )
        });
        if !output.status.success() {
            panic!(
                "slangc failed for {} ({}):\n{}\n{}",
                artifact.output_name,
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }

        let val = Command::new(&spirv_val)
            .args(["--target-env", "vulkan1.3"])
            .arg(&out_spv)
            .output()
            .unwrap_or_else(|err| {
                panic!(
                    "failed to execute `{}` for {}: {err}\n\
                     Install `spirv-val` (spirv-tools) on PATH or set SPIRV_VAL=/path/to/spirv-val.",
                    spirv_val.display(),
                    artifact.output_name,
                )
            });
        if !val.status.success() {
            panic!(
                "spirv-val rejected {} ({}):\n{}\n{}",
                artifact.output_name,
                val.status,
                String::from_utf8_lossy(&val.stdout),
                String::from_utf8_lossy(&val.stderr),
            );
        }
    }
}
