//! Compile the built-in catalog through the same decoder as external files.
#[path = "src/model.rs"]
mod model;
pub use model::{ColorTheme, Rgb, ThemePalette};
#[path = "src/definition.rs"]
mod definition;

use std::{fmt::Write, fs, path::PathBuf};

fn emit(p: ThemePalette) -> String {
    let rgb = |Rgb { red, green, blue }| format!("Rgb{{red:{red},green:{green},blue:{blue}}}");
    format!(
        "ThemePalette{{accent:{},background:{},surface:{},foreground:{},danger:{},success:{},warning:{}}}",
        rgb(p.accent),
        rgb(p.background),
        rgb(p.surface),
        rgb(p.foreground),
        rgb(p.danger),
        rgb(p.success),
        rgb(p.warning)
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=themes");
    println!("cargo:rerun-if-changed=src/model.rs");
    println!("cargo:rerun-if-changed=src/definition.rs");
    let mut paths = fs::read_dir("themes")?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    let default = definition::decode(&fs::read_to_string("themes/default.toml")?, None)?;
    let mut output = format!(
        "const DEFAULT: ColorTheme = ColorTheme{{dark:{},light:{}}};\n",
        emit(default.dark),
        emit(default.light)
    );
    output.push_str("const BUILTINS:&[(&str,ColorTheme)]=&[(\"default\",DEFAULT),\n");
    let mut presets = String::new();
    for file in paths {
        if file.extension().and_then(|s| s.to_str()) != Some("toml") {
            continue;
        }
        let id = file
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| definition::valid_name(s))
            .ok_or_else(|| format!("invalid theme filename {}", file.display()))?;
        if id == "default" {
            continue;
        }
        let theme = definition::decode(&fs::read_to_string(&file)?, Some(default))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        writeln!(
            output,
            "({id:?},ColorTheme{{dark:{},light:{}}}),",
            emit(theme.dark),
            emit(theme.light)
        )?;
        let mut label = id.to_owned();
        label[..1].make_ascii_uppercase();
        writeln!(presets, "({id:?},{label:?}),")?;
    }
    writeln!(output, "];\npub const PRESETS:&[(&str,&str)]=&[{presets}];")?;
    fs::write(
        PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?).join("catalog.rs"),
        output,
    )?;
    Ok(())
}
