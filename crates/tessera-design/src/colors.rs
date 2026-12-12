//! Semantic color roles for every built-in Tessera appearance.
//!
//! This module is the only production source of literal product colors in
//! `tessera-design`. Public roles use the grammar
//! `[scope_]role[_variant][_state]`: `menu_text_disabled`,
//! `application_surface_hover`, and `launcher_selection_surface`. The type
//! supplies the scope when a palette is already component-specific, as with
//! [`ControlCenterColors::surface_recessed`].
//!
//! Names describe product meaning, never pigments, numbered intensity,
//! opacity, an inspiration source, or a temporary visual treatment. Callers
//! consume these roles through [`crate::Design`] instead of constructing
//! literal colors or selecting an appearance themselves.

use optics_ui::Color;
use tessera_desktop::settings::{ColorScheme, Contrast};

use crate::Design;
use crate::settings::PageTint;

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
    /// Body of a floating chrome panel (dialogs, the switcher, the pivot,
    /// live previews, the Control Center, notifications).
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
    /// Validation emphasis for successful checks and completed operations.
    pub validation: Color,
}

impl ProductColors {
    fn dark() -> Self {
        Self {
            menu_text: Color::rgba(238, 240, 248, 255),
            menu_text_heading: Color::rgba(183, 188, 207, 255),
            menu_text_disabled: Color::rgba(160, 168, 188, 255),
            menu_border: Color::rgba(255, 255, 255, 36),
            menu_surface_hover: Color::rgba(255, 255, 255, 22),
            menu_surface_active: Color::rgba(255, 255, 255, 36),
            popover_surface: Color::rgba(44, 44, 46, 255),
            popover_border: Color::rgba(255, 255, 255, 34),
            panel_surface: Color::rgba(30, 30, 34, 255),
            panel_border: Color::rgba(255, 255, 255, 26),
            high_contrast_border: Color::rgba(132, 132, 140, 255),
            application_surface: Color::rgba(25, 28, 40, 255),
            application_text: Color::rgba(244, 246, 252, 255),
            application_accent: Color::rgba(102, 156, 255, 255),
            application_border: Color::rgba(255, 255, 255, 42),
            application_surface_hover: Color::rgba(255, 255, 255, 24),
            application_surface_active: Color::rgba(102, 156, 255, 56),
            slider_track: Color::rgba(255, 255, 255, 30),
            slider_fill: Color::rgba(102, 156, 255, 255),
            slider_knob: Color::rgba(255, 255, 255, 255),
            card_surface: Color::rgba(255, 255, 255, 14),
            modal_scrim: Color::rgba(8, 10, 18, 118),
            modal_scrim_text: Color::rgba(248, 250, 253, 255),
            parent_modal_scrim: Color::rgba(10, 12, 22, 140),
            attention_pulse_border: Color::rgba(120, 175, 255, 245),
            launcher_field_surface: Color::rgba(16, 19, 30, 236),
            launcher_field_border: Color::rgba(255, 255, 255, 44),
            launcher_selection_surface: Color::rgba(12, 15, 26, 96),
            shadow_ink: Color::rgba(0, 0, 0, 255),
            critical: Color::rgba(255, 72, 84, 255),
            validation: Color::rgba(190, 226, 255, 255),
        }
    }

    fn light() -> Self {
        Self {
            menu_text: Color::rgba(34, 38, 50, 255),
            menu_text_heading: Color::rgba(99, 105, 123, 255),
            menu_text_disabled: Color::rgba(133, 139, 156, 255),
            menu_border: Color::rgba(28, 32, 44, 36),
            menu_surface_hover: Color::rgba(28, 32, 44, 12),
            menu_surface_active: Color::rgba(28, 32, 44, 22),
            popover_surface: Color::rgba(255, 255, 255, 255),
            popover_border: Color::rgba(28, 32, 44, 26),
            panel_surface: Color::rgba(246, 246, 248, 255),
            panel_border: Color::rgba(28, 32, 44, 24),
            high_contrast_border: Color::rgba(118, 118, 126, 255),
            application_surface: Color::rgba(243, 245, 249, 255),
            application_text: Color::rgba(29, 33, 44, 255),
            application_accent: Color::rgba(43, 101, 232, 255),
            application_border: Color::rgba(28, 32, 44, 32),
            application_surface_hover: Color::rgba(28, 32, 44, 12),
            application_surface_active: Color::rgba(43, 101, 232, 44),
            slider_track: Color::rgba(28, 32, 44, 32),
            slider_fill: Color::rgba(43, 101, 232, 255),
            slider_knob: Color::rgba(255, 255, 255, 255),
            card_surface: Color::rgba(255, 255, 255, 96),
            modal_scrim: Color::rgba(28, 32, 44, 104),
            modal_scrim_text: Color::rgba(248, 250, 253, 255),
            parent_modal_scrim: Color::rgba(30, 36, 52, 110),
            attention_pulse_border: Color::rgba(45, 125, 245, 245),
            launcher_field_surface: Color::rgba(250, 251, 253, 244),
            launcher_field_border: Color::rgba(28, 32, 44, 30),
            launcher_selection_surface: Color::rgba(255, 255, 255, 72),
            shadow_ink: Color::rgba(12, 16, 26, 255),
            critical: Color::rgba(210, 40, 55, 255),
            validation: Color::rgba(30, 90, 200, 255),
        }
    }
}

/// Scheme-adaptive colors for the Control Center's solid-surface hierarchy.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ControlCenterColors {
    pub scheme: ColorScheme,
    pub background: Color,
    pub surface: Color,
    pub surface_recessed: Color,
    pub border: Color,
    /// Stroke width for nested tiles and controls on a Control Center card.
    /// Zero in normal contrast (tiles separate via tonal contrast alone);
    /// `1.0` in [`Contrast::High`] to reinforce boundaries.
    pub tile_border_width: f32,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub selection_surface: Color,
    pub accent_surface_hover: Color,
    pub accent_foreground: Color,
    pub control_track: Color,
    pub control_knob: Color,
}

impl ControlCenterColors {
    /// The canonical dark control-center colors.
    #[must_use]
    pub fn dark() -> Self {
        Self {
            scheme: ColorScheme::Dark,
            background: Color::rgba(18, 18, 20, 255),
            surface: Color::rgba(30, 30, 34, 255),
            surface_recessed: Color::rgba(20, 20, 23, 255),
            border: Color::rgba(255, 255, 255, 26),
            tile_border_width: 0.0,
            text: Color::rgba(242, 242, 247, 255),
            text_muted: Color::rgba(174, 174, 178, 255),
            accent: Color::rgba(10, 132, 255, 255),
            selection_surface: Color::rgba(24, 55, 86, 255),
            accent_surface_hover: Color::rgba(10, 132, 255, 36),
            accent_foreground: Color::rgba(255, 255, 255, 255),
            control_track: Color::rgba(120, 120, 128, 64),
            control_knob: Color::rgba(242, 242, 247, 255),
        }
    }

    /// The canonical light Control Center colors.
    #[must_use]
    pub fn light() -> Self {
        Self {
            scheme: ColorScheme::Light,
            background: Color::rgba(242, 242, 247, 255),
            surface: Color::rgba(255, 255, 255, 255),
            surface_recessed: Color::rgba(240, 240, 244, 255),
            border: Color::rgba(28, 32, 44, 24),
            tile_border_width: 0.0,
            text: Color::rgba(29, 29, 31, 255),
            text_muted: Color::rgba(99, 99, 102, 255),
            accent: Color::rgba(0, 122, 255, 255),
            selection_surface: Color::rgba(225, 238, 255, 255),
            accent_surface_hover: Color::rgba(0, 122, 255, 26),
            accent_foreground: Color::rgba(255, 255, 255, 255),
            control_track: Color::rgba(120, 120, 128, 48),
            control_knob: Color::rgba(255, 255, 255, 255),
        }
    }

    /// Apply contrast policy to this palette. High contrast strengthens
    /// borders, secondary text, and slider tracks, and turns on strokes for
    /// nested tiles; normal contrast keeps nested tiles borderless.
    #[must_use]
    pub fn with_contrast(self, contrast: Contrast) -> Self {
        if contrast != Contrast::High {
            return self;
        }
        let (edge, text_muted, control_track) = if self.is_light() {
            (
                Color::rgba(118, 118, 126, 255),
                Color::rgba(44, 44, 48, 255),
                Color::rgba(150, 150, 158, 255),
            )
        } else {
            (
                Color::rgba(132, 132, 140, 255),
                Color::rgba(222, 222, 228, 255),
                Color::rgba(110, 110, 118, 255),
            )
        };
        Self {
            border: edge,
            tile_border_width: 1.0,
            text_muted,
            control_track,
            ..self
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

impl Default for ControlCenterColors {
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
    /// Selection wash in the rail.
    pub nav_selected: Color,
    pub nav_hover: Color,
    pub nav_pressed: Color,
    /// The chosen segment of a segmented control.
    pub segment_thumb: Color,
    /// Off track of a switch; the knob is always [`Self::on_tint`].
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
    /// Glyphs and knobs drawn on a tint or the accent.
    pub on_tint: Color,
}

impl SettingsColors {
    /// The colors for `design`'s scheme, strengthened when `contrast` is
    /// [`Contrast::High`].
    #[must_use]
    pub fn for_design(design: &Design, contrast: Contrast) -> Self {
        let accent = design.colors.application_accent;
        let colors = if design.is_light() {
            Self::light(accent)
        } else {
            Self::dark(accent)
        };
        if contrast == Contrast::High {
            colors.high_contrast()
        } else {
            colors
        }
    }

    fn dark(accent: Color) -> Self {
        Self {
            light: false,
            high_contrast: false,
            canvas: Color::rgba(17, 17, 19, 255),
            rail: Color::rgba(25, 25, 28, 255),
            card: Color::rgba(31, 31, 35, 255),
            card_border: Color::rgba(42, 42, 47, 255),
            divider: Color::rgba(40, 40, 45, 255),
            control: Color::rgba(47, 47, 52, 255),
            control_hover: Color::rgba(57, 57, 63, 255),
            control_pressed: Color::rgba(66, 66, 72, 255),
            control_border: Color::rgba(58, 58, 64, 255),
            sunken: Color::rgba(20, 20, 23, 255),
            elevated: Color::rgba(44, 44, 49, 255),
            shadow: Color::rgba(0, 0, 0, 120),
            text: Color::rgba(242, 242, 247, 255),
            text_secondary: Color::rgba(168, 168, 175, 255),
            text_tertiary: Color::rgba(116, 116, 124, 255),
            accent,
            nav_selected: Color::rgba(40, 40, 45, 255),
            nav_hover: Color::rgba(33, 33, 37, 255),
            nav_pressed: Color::rgba(46, 46, 52, 255),
            segment_thumb: Color::rgba(70, 70, 77, 255),
            switch_track: Color::rgba(62, 62, 68, 255),
            switch_track_hover: Color::rgba(74, 74, 81, 255),
            slider_track: Color::rgba(62, 62, 68, 255),
            slider_knob: Color::rgba(255, 255, 255, 255),
            scrollbar_thumb: Color::rgba(255, 255, 255, 56),
            warning: Color::rgba(255, 166, 38, 255),
            critical: Color::rgba(255, 92, 82, 255),
            success: Color::rgba(64, 210, 104, 255),
            on_tint: Color::rgba(255, 255, 255, 255),
        }
    }

    fn light(accent: Color) -> Self {
        Self {
            light: true,
            high_contrast: false,
            canvas: Color::rgba(245, 245, 247, 255),
            rail: Color::rgba(236, 236, 240, 255),
            card: Color::rgba(255, 255, 255, 255),
            card_border: Color::rgba(222, 222, 227, 255),
            divider: Color::rgba(233, 233, 237, 255),
            control: Color::rgba(242, 242, 245, 255),
            control_hover: Color::rgba(232, 232, 237, 255),
            control_pressed: Color::rgba(222, 222, 228, 255),
            control_border: Color::rgba(214, 214, 220, 255),
            sunken: Color::rgba(232, 232, 237, 255),
            elevated: Color::rgba(255, 255, 255, 255),
            shadow: Color::rgba(15, 18, 28, 46),
            text: Color::rgba(29, 29, 31, 255),
            text_secondary: Color::rgba(96, 96, 102, 255),
            text_tertiary: Color::rgba(142, 142, 148, 255),
            accent,
            nav_selected: Color::rgba(222, 222, 228, 255),
            nav_hover: Color::rgba(229, 229, 234, 255),
            nav_pressed: Color::rgba(214, 214, 221, 255),
            segment_thumb: Color::rgba(255, 255, 255, 255),
            switch_track: Color::rgba(214, 214, 220, 255),
            switch_track_hover: Color::rgba(204, 204, 211, 255),
            slider_track: Color::rgba(216, 216, 222, 255),
            slider_knob: accent,
            scrollbar_thumb: Color::rgba(0, 0, 0, 60),
            warning: Color::rgba(214, 120, 0, 255),
            critical: Color::rgba(215, 40, 47, 255),
            success: Color::rgba(36, 160, 72, 255),
            on_tint: Color::rgba(255, 255, 255, 255),
        }
    }

    /// Strengthen every boundary and every secondary text tone. High
    /// contrast keeps the planes but makes each edge and label legible on its
    /// own, without relying on a subtle tonal step.
    fn high_contrast(self) -> Self {
        let (edge, secondary, tertiary, selected, track) = if self.light {
            (
                Color::rgba(118, 118, 126, 255),
                Color::rgba(44, 44, 48, 255),
                Color::rgba(78, 78, 84, 255),
                Color::rgba(200, 200, 208, 255),
                Color::rgba(150, 150, 158, 255),
            )
        } else {
            (
                Color::rgba(132, 132, 140, 255),
                Color::rgba(222, 222, 228, 255),
                Color::rgba(178, 178, 186, 255),
                Color::rgba(62, 62, 70, 255),
                Color::rgba(110, 110, 118, 255),
            )
        };
        Self {
            high_contrast: true,
            card_border: edge,
            divider: edge,
            control_border: edge,
            text_secondary: secondary,
            text_tertiary: tertiary,
            nav_selected: selected,
            switch_track: track,
            slider_track: track,
            ..self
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

/// Colors consumed by compositor render passes instead of components.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SceneColors {
    pub clear_color: Color,
    pub overview_scrim: Color,
    pub window_switcher_scrim: Color,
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
pub(crate) struct AvatarRoleColors {
    pub ring: Color,
    pub fallback_surface: Color,
    pub fallback_foreground: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AvatarColors {
    pub persona_header: AvatarRoleColors,
    pub lock_hero: AvatarRoleColors,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FloatingForegroundColors {
    pub primary: Color,
    pub contour: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AppearanceColors {
    pub product: ProductColors,
    pub selection_colors: SelectionColors,
    pub avatars: AvatarColors,
    pub floating_foreground: FloatingForegroundColors,
    pub scene: SceneColors,
    pub dock: DockColors,
}

pub(crate) fn dark_appearance() -> AppearanceColors {
    AppearanceColors {
        product: ProductColors::dark(),
        selection_colors: SelectionColors {
            surface_hover: Color::rgba(255, 255, 255, 6),
            surface_selected: Color::rgba(255, 255, 255, 3),
        },
        avatars: AvatarColors {
            persona_header: AvatarRoleColors {
                ring: Color::rgba(245, 158, 30, 132),
                fallback_surface: Color::rgba(24, 23, 22, 246),
                fallback_foreground: Color::rgba(236, 232, 222, 238),
            },
            lock_hero: AvatarRoleColors {
                ring: Color::rgba(255, 255, 255, 62),
                fallback_surface: Color::rgba(37, 49, 70, 255),
                fallback_foreground: Color::rgba(250, 251, 254, 255),
            },
        },
        floating_foreground: FloatingForegroundColors {
            primary: Color::rgba(248, 249, 252, 255),
            contour: Color::rgba(5, 7, 12, 48),
        },
        scene: SceneColors {
            clear_color: Color::rgba(30, 30, 46, 255),
            overview_scrim: Color::rgba(8, 10, 20, 255),
            window_switcher_scrim: Color::rgba(5, 7, 12, 255),
            interaction_domain_clear: Color::rgba(17, 20, 27, 255),
        },
        dock: dark_dock_colors(),
    }
}

pub(crate) fn light_appearance() -> AppearanceColors {
    AppearanceColors {
        product: ProductColors::light(),
        selection_colors: SelectionColors {
            surface_hover: Color::rgba(28, 32, 44, 7),
            surface_selected: Color::rgba(28, 32, 44, 4),
        },
        avatars: AvatarColors {
            persona_header: AvatarRoleColors {
                ring: Color::rgba(245, 158, 30, 132),
                fallback_surface: Color::rgba(246, 242, 234, 246),
                fallback_foreground: Color::rgba(56, 48, 36, 238),
            },
            lock_hero: AvatarRoleColors {
                ring: Color::rgba(28, 32, 44, 48),
                fallback_surface: Color::rgba(216, 222, 232, 255),
                fallback_foreground: Color::rgba(26, 31, 43, 255),
            },
        },
        floating_foreground: FloatingForegroundColors {
            primary: Color::rgba(30, 34, 46, 255),
            contour: Color::rgba(255, 255, 255, 72),
        },
        scene: SceneColors {
            clear_color: Color::rgba(243, 245, 249, 255),
            overview_scrim: Color::rgba(243, 245, 249, 255),
            window_switcher_scrim: Color::rgba(243, 245, 249, 255),
            interaction_domain_clear: Color::rgba(243, 245, 249, 255),
        },
        dock: light_dock_colors(),
    }
}

fn dark_dock_colors() -> DockColors {
    DockColors {
        running_dot_active: Color::rgba(236, 238, 245, 255),
        running_dot_inactive: Color::rgba(200, 204, 220, 170),
        section_divider: Color::rgba(255, 255, 255, 80),
        bar_surface_expanded: Color::rgba(30, 30, 34, 255),
        bar_surface_collapsed: Color::rgba(58, 58, 60, 255),
    }
}

fn light_dock_colors() -> DockColors {
    DockColors {
        running_dot_active: Color::rgba(24, 28, 42, 235),
        running_dot_inactive: Color::rgba(110, 118, 140, 160),
        section_divider: Color::rgba(0, 0, 0, 48),
        bar_surface_expanded: Color::rgba(246, 246, 248, 255),
        bar_surface_collapsed: Color::rgba(229, 229, 234, 255),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    #[test]
    fn adopted_appearances_preserve_exact_role_values() {
        let dark = dark_appearance();
        let light = light_appearance();

        assert_eq!(dark.product.menu_text, Color::rgba(238, 240, 248, 255));
        assert_eq!(
            dark.product.menu_surface_hover,
            Color::rgba(255, 255, 255, 22)
        );
        assert_eq!(light.product.critical, Color::rgba(210, 40, 55, 255));
        assert_eq!(light.product.validation, Color::rgba(30, 90, 200, 255));
        assert_eq!(dark.scene.clear_color, Color::rgba(30, 30, 46, 255));
        assert_eq!(dark.dock, dark_dock_colors());
        assert_eq!(light.dock, light_dock_colors());
        assert_ne!(dark.dock.running_dot_active, light.dock.running_dot_active);
    }

    #[test]
    fn control_center_colors_are_opaque_and_follow_the_scheme() {
        let dark = ControlCenterColors::dark();
        let light = ControlCenterColors::light();

        assert_eq!(dark.scheme, ColorScheme::Dark);
        assert_eq!(light.scheme, ColorScheme::Light);
        assert_eq!(dark.accent, Color::rgba(10, 132, 255, 255));
        assert_eq!(light.accent, Color::rgba(0, 122, 255, 255));
        assert_eq!(ControlCenterColors::for_scheme(ColorScheme::System), dark);

        for colors in [dark, light] {
            assert_eq!(colors.background.components().3, 255);
            assert_eq!(colors.surface.components().3, 255);
            assert_eq!(colors.surface_recessed.components().3, 255);
            assert_eq!(colors.selection_surface.components().3, 255);
        }
    }

    #[test]
    fn product_color_literals_stay_in_the_color_module() {
        fn inspect(path: &Path) {
            for entry in fs::read_dir(path).expect("read design source directory") {
                let path = entry.expect("read design source entry").path();
                if path.is_dir() {
                    inspect(&path);
                } else if path.extension().and_then(|value| value.to_str()) == Some("rs")
                    && path.file_name().and_then(|value| value.to_str()) != Some("colors.rs")
                {
                    let source = fs::read_to_string(&path).expect("read design source file");
                    assert!(
                        !source.contains("Color::rgba("),
                        "literal product color escaped colors.rs: {}",
                        path.display()
                    );
                }
            }
        }

        inspect(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    }
}
