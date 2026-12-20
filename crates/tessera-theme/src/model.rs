/// An sRGB color stored without an alpha channel.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Rgb {
    /// Parse the canonical configuration representation (`#RRGGBB`).
    pub fn parse_hex(value: &str) -> Result<Self, &'static str> {
        let bytes = value.as_bytes();
        if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
            return Err("color must use #RRGGBB");
        }
        let component = |start| {
            u8::from_str_radix(&value[start..start + 2], 16).map_err(|_| "color must use #RRGGBB")
        };
        Ok(Self {
            red: component(1)?,
            green: component(3)?,
            blue: component(5)?,
        })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.red, self.green, self.blue)
    }

    /// Relative luminance of opaque sRGB, in linear light.
    pub fn luminance(self) -> f64 {
        let linear = |v: f64| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = self.normalized();
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    pub fn contrast_ratio(self, other: Self) -> f64 {
        let a = self.luminance();
        let b = other.luminance();
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Components normalized to the Settings portal `(ddd)` representation.
    pub fn normalized(self) -> (f64, f64, f64) {
        (
            f64::from(self.red) / 255.0,
            f64::from(self.green) / 255.0,
            f64::from(self.blue) / 255.0,
        )
    }
}

/// File-supplied, opaque sRGB inputs. The compositor resolves the file
/// once and publishes both variants so clients can preview a scheme change.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub accent: Rgb,
    pub background: Rgb,
    pub surface: Rgb,
    pub foreground: Rgb,
    pub danger: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorTheme {
    pub dark: ThemePalette,
    pub light: ThemePalette,
}
