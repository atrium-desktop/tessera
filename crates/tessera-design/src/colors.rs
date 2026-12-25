//! Semantic color roles for every built-in Tessera appearance.
//!
//! This module is the only production source of literal product colors in
//! `tessera-design`. Public roles use the grammar
//! `[scope_]role[_variant][_state]`: `menu_text_disabled`,
//! `application_surface_hover`, and `launcher_selection_surface`. The type
//! supplies the scope when a palette is already component-specific, as with
//! [`DialColors::surface_recessed`].
//!
//! Names describe product meaning, never pigments, numbered intensity,
//! opacity, an inspiration source, or a temporary visual treatment. Callers
//! consume these roles through [`crate::Design`] instead of constructing
//! literal colors or selecting an appearance themselves.

use optics_ui::Color;
use tessera_desktop::settings::{ColorScheme, Contrast};
use tessera_theme::{Rgb as AccentColor, Semantic};

use crate::Design;
use crate::settings::PageTint;
use crate::tokens::DefaultPortraitColors;

pub(crate) fn opaque(rgb: AccentColor) -> Color {
    Color::rgba(rgb.red, rgb.green, rgb.blue, 255)
}

fn srgb_to_linear(channel: u8) -> f32 {
    let c = f32::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

/// Blend two opaque colors in linear light (`t = 0.0` -> `a`, `t = 1.0` -> `b`).
pub(crate) fn mix_opaque(a: Color, b: Color, t: f32) -> Color {
    let (ar, ag, ab, _) = a.components();
    let (br, bg, bb, _) = b.components();
    let lerp = |x: u8, y: u8| {
        let lx = srgb_to_linear(x);
        let ly = srgb_to_linear(y);
        linear_to_srgb(lx + (ly - lx) * t)
    };
    Color::rgba(lerp(ar, br), lerp(ag, bg), lerp(ab, bb), 255)
}

#[cfg(test)]
fn rgb(color: Color) -> AccentColor {
    let (red, green, blue, alpha) = color.components();
    debug_assert_eq!(alpha, 255);
    AccentColor { red, green, blue }
}

/// Semantic color roles shared across Tessera-owned surfaces.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ProductColors {
    pub menu_text: Color,
    pub menu_text_heading: Color,
    pub menu_text_disabled: Color,
    pub menu_border: Color,
    pub menu_surface_hover: Color,
    pub menu_surface_active: Color,
    /// Body of text-bearing transient surfaces (menus, tooltips). Every
    /// chrome body is declared here fully opaque; the active material
    /// ([`crate::Design::with_material`]) sets its alpha.
    pub popover_surface: Color,
    pub popover_border: Color,
    /// Body of a floating chrome panel (dialogs, Reel, the pivot,
    /// live previews, Dial, notifications).
    pub panel_surface: Color,
    /// Hairline boundary of a floating chrome panel (used by translucent and
    /// frosted materials that lack an optical shader rim).
    pub panel_border: Color,
    /// High-contrast boundary drawn around floating chrome when
    /// [`Contrast::High`] is active.
    pub high_contrast_border: Color,
    pub application_surface: Color,
    pub application_text: Color,
    pub application_accent: Color,
    pub accent_text: Color,
    pub accent_hover: Color,
    pub accent_pressed: Color,
    pub focus_ring: Color,
    pub on_accent: Color,
    pub application_border: Color,
    pub application_surface_hover: Color,
    pub application_surface_active: Color,
    pub slider_track: Color,
    pub slider_fill: Color,
    pub slider_knob: Color,
    pub card_surface: Color,
    /// Full-screen veil behind modal chrome.
    pub modal_scrim: Color,
    /// Foreground for content drawn directly on [`Self::modal_scrim`].
    pub modal_scrim_text: Color,
    /// Translucent scrim wash over a parent window suspended by an active modal descendant.
    pub parent_modal_scrim: Color,
    /// Luminous halo border color for an active modal child during an attention pulse.
    pub attention_pulse_border: Color,
    pub launcher_field_surface: Color,
    pub launcher_field_border: Color,
    pub launcher_selection_surface: Color,
    /// Ink of the painted elevation halo beneath a floating surface.
    ///
    /// A flat product casts its shadow as a few low-alpha fills rather than a
    /// blur pass, so the halo needs its own neutral: near-black in both
    /// appearances, because a shadow darkens whatever is beneath it.
    pub shadow_ink: Color,
    /// Critical emphasis for destructive actions, errors, and alerts.
    pub critical: Color,
    /// Boundary of read-only windows in the overview.
    pub read_only_border: Color,
    /// Validation emphasis for successful checks and completed operations.
    pub validation: Color,
}

impl ProductColors {
    pub(crate) fn new(s: Semantic, light: bool, high: bool) -> Self {
        let text = opaque(s.text);
        let surface = opaque(s.surface);
        let accent = opaque(s.accent.solid);
        let ink = if light {
            Color::rgba(28, 32, 44, 255)
        } else {
            Color::rgba(255, 255, 255, 255)
        };
        let border = |a| {
            if high {
                opaque(s.border)
            } else {
                ink.with_alpha(a)
            }
        };
        Self {
            menu_text: text,
            menu_text_heading: opaque(s.secondary),
            menu_text_disabled: opaque(s.secondary),
            menu_border: border(36),
            menu_surface_hover: ink.with_alpha(if light { 12 } else { 22 }),
            menu_surface_active: opaque(s.accent.subtle),
            popover_surface: surface,
            popover_border: border(if light { 26 } else { 34 }),
            panel_surface: surface,
            panel_border: border(if light { 24 } else { 26 }),
            high_contrast_border: opaque(s.border),
            application_surface: opaque(s.background),
            application_text: text,
            application_accent: accent,
            on_accent: opaque(s.accent.on_solid),
            accent_text: opaque(s.accent.foreground),
            accent_hover: opaque(s.accent.hover),
            accent_pressed: opaque(s.accent.pressed),
            focus_ring: opaque(s.accent.focus),
            application_border: border(if light { 32 } else { 42 }),
            application_surface_hover: ink.with_alpha(if light { 12 } else { 24 }),
            application_surface_active: accent.with_alpha(if light { 44 } else { 56 }),
            slider_track: if high {
                opaque(s.border)
            } else {
                opaque(s.pressed)
            },
            slider_fill: accent,
            // Optics draws the slider knob with no outline or shadow, so the
            // knob must contrast directly with the card behind it rather than
            // borrowing `on_solid` (black in dark mode, white in light mode).
            slider_knob: if light { accent } else { text },
            card_surface: opaque(s.control),
            modal_scrim: if light {
                ink.with_alpha(104)
            } else {
                Color::rgba(8, 10, 18, 118)
            },
            modal_scrim_text: Color::rgba(248, 250, 253, 255),
            parent_modal_scrim: if light {
                Color::rgba(30, 36, 52, 110)
            } else {
                Color::rgba(10, 12, 22, 140)
            },
            attention_pulse_border: opaque(s.accent.focus).with_alpha(245),
            launcher_field_surface: opaque(s.background).with_alpha(if light { 244 } else { 236 }),
            launcher_field_border: border(if light { 30 } else { 44 }),
            launcher_selection_surface: surface.with_alpha(if light { 72 } else { 96 }),
            shadow_ink: if light {
                Color::rgba(12, 16, 26, 255)
            } else {
                Color::rgba(0, 0, 0, 255)
            },
            read_only_border: opaque(s.warning),
            critical: opaque(s.danger),
            validation: opaque(s.success),
        }
    }
}

/// Scheme-adaptive colors for Dial's solid-surface hierarchy.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DialColors {
    pub pressed_overlay: Color,
    pub scheme: ColorScheme,
    pub background: Color,
    pub surface: Color,
    pub surface_recessed: Color,
    pub border: Color,
    /// Stroke width for nested tiles and controls on a Dial card.
    /// Zero in normal contrast (tiles separate via tonal contrast alone);
    /// `1.0` in [`Contrast::High`] to reinforce boundaries.
    pub tile_border_width: f32,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub selection_surface: Color,
    pub accent_surface_hover: Color,
    pub accent_foreground: Color,
    pub control_track: Color,
    pub control_knob: Color,
}

impl DialColors {
    pub fn dark() -> Self {
        Design::dark().dial_colors()
    }
    pub fn light() -> Self {
        Design::light().dial_colors()
    }

    pub(crate) fn for_design(design: &Design) -> Self {
        let s = design.semantic;
        let c = design.colors;
        Self {
            scheme: design.scheme,
            pressed_overlay: Color::rgba(0, 0, 0, 22),
            background: c.application_surface,
            surface: opaque(s.surface),
            surface_recessed: opaque(s.control),
            border: c.panel_border,
            tile_border_width: if design.contrast == Contrast::High {
                1.
            } else {
                0.
            },
            text: c.application_text,
            text_muted: opaque(s.secondary),
            accent: c.application_accent,
            accent_text: c.accent_text,
            accent_foreground: c.on_accent,
            selection_surface: opaque(s.accent.subtle),
            accent_surface_hover: c.application_accent.with_alpha(if design.is_light() {
                26
            } else {
                36
            }),
            control_track: c.slider_track,
            control_knob: c.slider_knob,
        }
    }

    /// Stroke `(color, width)` for a nested tile or control inside a Control
    /// Center card. Borderless in normal contrast; crisp hairline in
    /// [`Contrast::High`].
    #[must_use]
    pub fn tile_border(&self, active: bool) -> (Color, f32) {
        if self.tile_border_width <= 0.0 {
            (Color::TRANSPARENT, 0.0)
        } else if active {
            (self.accent, self.tile_border_width)
        } else {
            (self.border, self.tile_border_width)
        }
    }

    /// Resolve colors from a desktop color-scheme preference.
    #[must_use]
    pub fn for_scheme(scheme: ColorScheme) -> Self {
        match scheme.or_dark() {
            ColorScheme::Dark | ColorScheme::System => Self::dark(),
            ColorScheme::Light => Self::light(),
        }
    }

    #[must_use]
    pub fn is_light(&self) -> bool {
        self.scheme == ColorScheme::Light
    }
}

impl Default for DialColors {
    fn default() -> Self {
        Self::dark()
    }
}

/// The Settings window's color planes and control colors.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SettingsColors {
    pub light: bool,
    pub high_contrast: bool,
    /// Page background.
    pub canvas: Color,
    /// Navigation rail, one plane above the canvas.
    pub rail: Color,
    /// Resting surface of a settings group.
    pub card: Color,
    pub card_border: Color,
    /// Hairline between rows that share a card.
    pub divider: Color,
    /// Resting surface of a control that sits on a card.
    pub control: Color,
    pub control_hover: Color,
    pub control_pressed: Color,
    pub control_border: Color,
    /// Wells: text fields, segmented tracks.
    pub sunken: Color,
    /// Menus, popovers, and the floating apply bar.
    pub elevated: Color,
    pub shadow: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub accent: Color,
    pub accent_text: Color,
    /// Selection wash in the rail.
    pub nav_selected: Color,
    pub nav_hover: Color,
    pub nav_pressed: Color,
    /// The chosen segment of a segmented control.
    pub segment_thumb: Color,
    /// Off track of a switch.
    pub switch_track: Color,
    pub switch_track_hover: Color,
    pub slider_track: Color,
    /// The slider skin draws its knob with no outline or shadow, so a white
    /// knob would vanish on a white card: the light scheme uses the accent.
    pub slider_knob: Color,
    pub scrollbar_thumb: Color,
    pub warning: Color,
    pub critical: Color,
    pub success: Color,
    /// Glyphs on category tints. The system accent has its own ink.
    pub on_tint: Color,
    pub on_accent: Color,
}

impl SettingsColors {
    /// Resolve the Settings window from the same scheme and contrast as chrome.
    #[must_use]
    pub fn for_design(design: &Design) -> Self {
        let s = design.semantic;
        let c = design.colors;
        let light = design.is_light();
        let high = design.contrast == Contrast::High;
        let surface = opaque(s.surface);
        let control = opaque(s.control);
        let edge = opaque(s.border);
        let rule = if high {
            edge
        } else {
            surface.lerp(c.application_text, 0.12)
        };
        Self {
            light,
            high_contrast: high,
            canvas: c.application_surface,
            rail: if light {
                control
            } else {
                c.application_surface.lerp(surface, 0.5)
            },
            card: surface,
            card_border: rule,
            divider: rule,
            control,
            control_hover: opaque(s.hover),
            control_pressed: opaque(s.pressed),
            control_border: edge,
            sunken: if light {
                opaque(s.hover)
            } else {
                opaque(s.recessed)
            },
            elevated: surface,
            shadow: c.shadow_ink.with_alpha(if light { 46 } else { 120 }),
            text: c.application_text,
            text_secondary: opaque(s.secondary),
            text_tertiary: opaque(s.secondary),
            accent: c.application_accent,
            accent_text: c.accent_text,
            nav_selected: opaque(s.accent.subtle),
            nav_hover: opaque(s.hover),
            nav_pressed: opaque(s.pressed),
            segment_thumb: if light { surface } else { opaque(s.pressed) },
            switch_track: edge,
            switch_track_hover: edge.lerp(c.application_text, 0.12),
            slider_track: c.slider_track,
            slider_knob: c.slider_knob,
            scrollbar_thumb: c.application_text.with_alpha(60),
            warning: opaque(s.warning),
            critical: c.critical,
            success: c.validation,
            on_tint: Color::rgba(255, 255, 255, 255),
            on_accent: c.on_accent,
        }
    }

    /// The resolved color of a page tint, tuned per scheme like the system
    /// colors it follows.
    #[must_use]
    pub fn tint(&self, tint: PageTint) -> Color {
        let (dark, light) = match tint {
            PageTint::Blue => ((10, 132, 255), (0, 122, 255)),
            PageTint::Indigo => ((94, 92, 230), (88, 86, 214)),
            PageTint::Purple => ((191, 90, 242), (175, 82, 222)),
            PageTint::Pink => ((255, 55, 95), (255, 45, 85)),
            PageTint::Orange => ((255, 149, 10), (255, 141, 0)),
            PageTint::Green => ((48, 196, 84), (40, 186, 78)),
            PageTint::Teal => ((50, 178, 205), (36, 160, 190)),
            PageTint::Graphite => ((128, 128, 136), (138, 138, 146)),
        };
        let (r, g, b) = if self.light { light } else { dark };
        Color::rgba(r, g, b, 255)
    }
}

/// Lock overlays preserve their own ink on photographs, regardless of scheme.
#[derive(Clone, Copy)]
pub struct LockColors {
    pub foreground: Color,
    pub muted: Color,
    pub avatar_fill: [u8; 3],
    pub avatar_foreground: Color,
    pub default_portrait: DefaultPortraitColors,
    pub error: Color,
    pub diagnostic_text: Color,
    pub diagnostic_error: Color,
}

impl Design {
    #[must_use]
    pub fn lock_colors(&self, solid: bool) -> LockColors {
        let light = self.is_light() && solid;
        let hero = self.avatars.lock_hero;
        let default_portrait = if self.is_light() && !solid {
            // Photographic wallpapers dim to a dark surface even in Light mode;
            // keep the default portrait on the dark overlay side while honoring
            // the active accent and contrast policy.
            let dark_overlay = Design::build(
                tessera_theme::ThemePalette {
                    accent: self.palette().accent,
                    ..tessera_theme::ColorTheme::default().dark
                },
                ColorScheme::Dark,
                self.contrast,
            );
            dark_overlay.avatars.lock_hero.default_portrait
        } else {
            hero.default_portrait
        };
        let (r, g, b, _) = hero.fallback_surface.components();
        LockColors {
            foreground: if light {
                Color::rgba(25, 30, 42, 255)
            } else {
                Color::rgba(247, 248, 252, 255)
            },
            muted: if light {
                Color::rgba(48, 56, 72, 174)
            } else {
                Color::rgba(229, 233, 242, 176)
            },
            avatar_fill: [r, g, b],
            avatar_foreground: hero.fallback_foreground,
            default_portrait,
            error: if light {
                self.colors.critical
            } else {
                Color::rgba(255, 174, 168, 255)
            },
            diagnostic_text: Color::rgba(255, 255, 255, 255),
            diagnostic_error: Color::rgba(255, 176, 176, 255),
        }
    }
}

/// An untinted image multiplier. Preserve the source's own RGB.
pub fn image_opacity(alpha: u8) -> Color {
    Color::rgba(255, 255, 255, alpha)
}

/// Colors consumed by compositor render passes instead of components.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SceneColors {
    pub clear_color: Color,
    pub vista_scrim: Color,
    pub reel_scrim: Color,
    pub interaction_domain_clear: Color,
}

/// Painted colors of the Dock's flat body and its tile decorations.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DockColors {
    pub running_dot_active: Color,
    pub running_dot_inactive: Color,
    pub section_divider: Color,
    /// Flat body of the dock's expanded bar.
    pub bar_surface_expanded: Color,
    /// Flat body of the dock's collapsed capsule. Slightly lifted from the
    /// expanded bar so a resting edge indicator still reads as a control
    /// rather than as a hairline artifact.
    pub bar_surface_collapsed: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SelectionColors {
    pub surface_hover: Color,
    pub surface_selected: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AvatarColors {
    pub lock_ring: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FloatingForegroundColors {
    pub primary: Color,
    pub contour: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AppearanceColors {
    pub selection_colors: SelectionColors,
    pub avatars: AvatarColors,
    pub floating_foreground: FloatingForegroundColors,
    pub scene: SceneColors,
}

pub(crate) fn dark_appearance() -> AppearanceColors {
    AppearanceColors {
        selection_colors: SelectionColors {
            surface_hover: Color::rgba(255, 255, 255, 6),
            surface_selected: Color::rgba(255, 255, 255, 3),
        },
        avatars: AvatarColors {
            lock_ring: Color::rgba(255, 255, 255, 62),
        },
        floating_foreground: FloatingForegroundColors {
            primary: Color::rgba(248, 249, 252, 255),
            contour: Color::rgba(5, 7, 12, 48),
        },
        scene: SceneColors {
            clear_color: Color::rgba(30, 30, 46, 255),
            vista_scrim: Color::rgba(8, 10, 20, 255),
            reel_scrim: Color::rgba(5, 7, 12, 255),
            interaction_domain_clear: Color::rgba(17, 20, 27, 255),
        },
    }
}

pub(crate) fn light_appearance() -> AppearanceColors {
    AppearanceColors {
        selection_colors: SelectionColors {
            surface_hover: Color::rgba(28, 32, 44, 7),
            surface_selected: Color::rgba(28, 32, 44, 4),
        },
        avatars: AvatarColors {
            lock_ring: Color::rgba(28, 32, 44, 48),
        },
        floating_foreground: FloatingForegroundColors {
            primary: Color::rgba(30, 34, 46, 255),
            contour: Color::rgba(255, 255, 255, 72),
        },
        scene: SceneColors {
            clear_color: Color::rgba(243, 245, 249, 255),
            vista_scrim: Color::rgba(243, 245, 249, 255),
            reel_scrim: Color::rgba(243, 245, 249, 255),
            interaction_domain_clear: Color::rgba(243, 245, 249, 255),
        },
    }
}

impl DockColors {
    pub(crate) fn new(s: Semantic, light: bool) -> Self {
        Self {
            running_dot_active: opaque(s.text),
            running_dot_inactive: opaque(s.secondary).with_alpha(170),
            section_divider: opaque(s.text).with_alpha(if light { 48 } else { 80 }),
            bar_surface_expanded: opaque(s.surface),
            bar_surface_collapsed: opaque(s.hover),
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn adopted_appearances_preserve_exact_role_values() {
        let dark = Design::dark();
        let light = Design::light();

        assert_eq!(dark.colors.menu_text, Color::rgba(244, 246, 252, 255));
        assert_eq!(
            dark.colors.menu_surface_hover,
            Color::rgba(255, 255, 255, 22)
        );
        assert_eq!(light.colors.critical, opaque(light.semantic.danger));
        assert_eq!(light.colors.validation, opaque(light.semantic.success));
        assert_eq!(dark.scene.clear_color, Color::rgba(30, 30, 46, 255));
        assert_eq!(dark.dock.bar_surface_expanded, dark.colors.panel_surface);
        assert_eq!(light.dock.bar_surface_expanded, light.colors.panel_surface);
        assert_ne!(dark.dock.running_dot_active, light.dock.running_dot_active);
    }

    #[test]
    fn dial_colors_are_opaque_and_follow_the_scheme() {
        let dark = DialColors::dark();
        let light = DialColors::light();

        assert_eq!(dark.scheme, ColorScheme::Dark);
        assert_eq!(light.scheme, ColorScheme::Light);
        assert_eq!(
            dark.accent,
            opaque(tessera_theme::ColorTheme::default().dark.accent)
        );
        assert_eq!(
            light.accent,
            opaque(tessera_theme::ColorTheme::default().light.accent)
        );
        assert_eq!(DialColors::for_scheme(ColorScheme::System), dark);

        for colors in [dark, light] {
            assert_eq!(colors.background.components().3, 255);
            assert_eq!(colors.surface.components().3, 255);
            assert_eq!(colors.surface_recessed.components().3, 255);
            assert_eq!(colors.selection_surface.components().3, 255);
            // Slider knobs have no outline or shadow, so they must contrast
            // clearly with the tile surface they sit on in both schemes.
            assert!(
                rgb(colors.control_knob).contrast_ratio(rgb(colors.surface_recessed)) >= 3.0,
                "{:?} knob {:?} lacks contrast against tile {:?}",
                colors.scheme,
                colors.control_knob,
                colors.surface_recessed
            );
        }
        // Dark tiles lift above the sheet; light tiles step down from the sheet.
        assert!(rgb(dark.surface_recessed).luminance() > rgb(dark.surface).luminance());
        assert!(rgb(light.surface_recessed).luminance() < rgb(light.surface).luminance());

        // Every bundled preset must preserve knob contrast and off-switch knob
        // contrast in both schemes and contrast modes.
        for name in std::iter::once("default").chain(tessera_theme::PRESETS.iter().map(|p| p.0)) {
            let loaded = tessera_theme::builtin(name).unwrap();
            for scheme in [ColorScheme::Dark, ColorScheme::Light] {
                for contrast in [Contrast::Normal, Contrast::High] {
                    let prefs = tessera_desktop::settings::DesktopPreferences {
                        color_scheme: scheme,
                        contrast,
                        ..Default::default()
                    };
                    let cc = Design::from_theme(&prefs, Some(loaded)).dial_colors();
                    assert!(
                        rgb(cc.control_knob).contrast_ratio(rgb(cc.surface_recessed)) >= 3.0,
                        "{name} {scheme:?} {contrast:?} slider knob lacks contrast"
                    );
                    let min_text = if contrast == Contrast::High { 7.0 } else { 4.5 };
                    assert!(
                        rgb(cc.text_muted).contrast_ratio(rgb(cc.surface_recessed)) >= min_text,
                        "{name} {scheme:?} {contrast:?} off-switch knob lacks contrast"
                    );
                }
            }
        }
    }

    #[test]
    fn custom_accents_keep_opaque_ink_readable_in_both_schemes() {
        use tessera_desktop::settings::DesktopPreferences;
        for scheme in [ColorScheme::Dark, ColorScheme::Light, ColorScheme::System] {
            for value in [
                "#000000", "#FFFFFF", "#FF0000", "#FFFF00", "#777777", "#0000FF",
            ] {
                let prefs = DesktopPreferences {
                    color_scheme: scheme,
                    accent_color: Some(AccentColor::parse_hex(value).unwrap()),
                    ..Default::default()
                };
                let normal = Design::for_preferences(&prefs);
                let high = normal.with_contrast(Contrast::High);
                assert_eq!(high.with_contrast(Contrast::Normal), normal);
                for (design, minimum) in [(normal, 4.5), (high, 7.0)] {
                    let colors = design.colors;
                    let accent = colors.application_accent;
                    let hud = design.dial_colors();
                    let settings = SettingsColors::for_design(&design);
                    assert!(
                        rgb(colors.accent_text).contrast_ratio(rgb(colors.application_surface))
                            >= minimum
                    );
                    assert!(rgb(accent).contrast_ratio(rgb(colors.on_accent)) >= 4.5);
                    assert_eq!(accent, colors.slider_fill);
                    assert_eq!(accent, hud.accent);
                    assert_eq!(accent, settings.accent);
                    assert_eq!(accent, crate::themes::application_base(&design).accent());
                    assert_eq!(colors.on_accent, hud.accent_foreground);
                    assert_eq!(colors.on_accent, settings.on_accent);
                    assert_eq!(
                        colors.critical,
                        Design::for_scheme(scheme)
                            .with_contrast(design.contrast)
                            .colors
                            .critical
                    );
                }
            }
        }
    }

    #[test]
    fn explicit_accent_overrides_file_and_material_round_trips_are_lossless() {
        use tessera_desktop::settings::{ColorTheme, DesktopPreferences, Material};
        let hex = |s| AccentColor::parse_hex(s).unwrap();
        use tessera_theme::ThemePalette;
        let dark = ThemePalette {
            accent: hex("#FFDDEE"),
            background: hex("#111827"),
            surface: hex("#223344"),
            foreground: hex("#F9FAFB"),
            ..ColorTheme::default().dark
        };
        let light = ThemePalette {
            accent: hex("#421542"),
            background: hex("#F0F5FA"),
            surface: hex("#F8FFFF"),
            foreground: hex("#223344"),
            ..ColorTheme::default().light
        };
        for (color_scheme, palette, override_color) in [
            (ColorScheme::System, dark, hex("#AAFFCC")),
            (ColorScheme::Light, light, hex("#122345")),
        ] {
            let mut prefs = DesktopPreferences {
                color_scheme,
                ..Default::default()
            };
            let resolve = |prefs: &DesktopPreferences| {
                Design::from_theme(prefs, Some(ColorTheme { dark, light }))
            };
            let original = resolve(&prefs);
            assert_eq!(original.colors.application_accent, opaque(palette.accent));
            assert_eq!(original.colors.application_text, opaque(palette.foreground));
            assert_eq!(original.surfaces.menu.body, opaque(palette.surface));
            prefs.accent_color = Some(override_color);
            let design = resolve(&prefs);
            let accent = opaque(override_color);
            assert_eq!(design.colors.application_accent, accent);
            assert_eq!(
                design.colors.application_surface_active,
                accent.with_alpha(if design.is_light() { 44 } else { 56 })
            );
            assert_eq!(design.dial_colors().surface, opaque(palette.surface));
            assert_eq!(
                SettingsColors::for_design(&design).canvas,
                opaque(palette.background)
            );
            assert_eq!(design.avatars.lock_hero.fallback_surface, accent);
            let glass = design.with_material(Material::LiquidGlass);
            assert_eq!(glass.colors.application_accent, accent);
            assert_eq!(
                glass
                    .with_material(Material::Translucent)
                    .with_material(Material::Opaque),
                design
            );
            prefs.accent_color = None;
            assert_eq!(resolve(&prefs), original);
        }
    }
}
