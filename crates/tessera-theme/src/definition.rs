use super::{ColorTheme, Rgb, ThemePalette};

pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    schema_version: u32,
    dark: Plane,
    light: Plane,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Plane {
    accent: String,
    background: String,
    surface: String,
    foreground: String,
    danger: Option<String>,
    success: Option<String>,
    warning: Option<String>,
}

impl Plane {
    fn validate(self, light: bool, base: Option<ThemePalette>) -> Result<ThemePalette, String> {
        let name = if light { "light" } else { "dark" };
        let color = |field: &str, value: &str| {
            Rgb::parse_hex(value).map_err(|_| format!("{name}.{field} must use #RRGGBB"))
        };
        let status = |field: &str, value: Option<String>, fallback: Option<Rgb>| match value {
            Some(s) => color(field, &s),
            None => fallback.ok_or_else(|| format!("missing {name}.{field}")),
        };
        let p = ThemePalette {
            accent: color("accent", &self.accent)?,
            background: color("background", &self.background)?,
            surface: color("surface", &self.surface)?,
            foreground: color("foreground", &self.foreground)?,
            danger: status("danger", self.danger, base.map(|p| p.danger))?,
            success: status("success", self.success, base.map(|p| p.success))?,
            warning: status("warning", self.warning, base.map(|p| p.warning))?,
        };
        for (field, plane) in [("background", p.background), ("surface", p.surface)] {
            // Keep enough luminance headroom for 7:1 ink and interactive states.
            if (light && plane.luminance() < 0.75) || (!light && plane.luminance() > 0.08) {
                return Err(format!(
                    "{name}.{field} needs relative luminance <= 0.08 in dark or >= 0.75 in light"
                ));
            }
            if p.foreground.contrast_ratio(plane) < 4.5 {
                return Err(format!(
                    "{name}.foreground needs contrast >= 4.5 against {field}"
                ));
            }
        }
        Ok(p)
    }
}

pub(crate) fn decode(text: &str, defaults: Option<ColorTheme>) -> Result<ColorTheme, String> {
    let d: Definition = toml::from_str(text).map_err(|e| e.to_string())?;
    if d.schema_version != 1 {
        return Err(format!(
            "unsupported color theme schema {}",
            d.schema_version
        ));
    }
    Ok(ColorTheme {
        dark: d.dark.validate(false, defaults.map(|t| t.dark))?,
        light: d.light.validate(true, defaults.map(|t| t.light))?,
    })
}
