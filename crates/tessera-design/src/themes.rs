//! optics-ui theme factories for product-level surfaces.

use optics_ui::{Color, Shadow, Theme};

use crate::Design;

pub use tessera_theme::PRESETS;

/// Apply the shared compact menu appearance to an existing optics-ui theme.
#[must_use]
pub fn menu(base: Theme, design: &Design) -> Theme {
    base.with_bg(design.colors.popover_surface)
        .with_fg(design.colors.menu_text)
        .with_border(design.colors.menu_border)
        .with_hover(design.colors.menu_surface_hover)
        .with_active(design.colors.menu_surface_active)
        .with_corner_radius(design.radii.menu_item)
        .with_border_width(0.0)
}

/// Derive the subdued menu-heading theme without changing other menu tokens.
#[must_use]
pub fn menu_heading(menu: Theme, design: &Design) -> Theme {
    menu.with_fg(design.colors.menu_text_heading)
}

/// Derive the inert-row menu theme without changing other menu tokens.
#[must_use]
pub fn menu_disabled(menu: Theme, design: &Design) -> Theme {
    menu.with_fg(design.colors.menu_text_disabled)
}

/// The application theme used by System Settings and trusted chrome surfaces.
///
/// The optics-ui base must match the design's scheme: it supplies the widget
/// defaults the tokens below do not override (caret, selection, focus ring),
/// which would sit on the wrong tonal side otherwise.
#[must_use]
pub fn application(design: &Design) -> Theme {
    let base = application_base(design);
    let menu_surface = design.surfaces.menu;
    let overlay_alpha = (menu_surface.shadow_alpha * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let overlay_shadow = Shadow::new(
        0.0,
        menu_surface.shadow_offset_y,
        menu_surface.shadow_blur,
        0.0,
        design.colors.shadow_ink.with_alpha(overlay_alpha),
    );
    base.with_bg(design.colors.application_surface)
        .with_border(design.colors.application_border)
        .with_hover(design.colors.application_surface_hover)
        .with_active(design.colors.application_surface_active)
        .with_error(design.colors.critical)
        .with_success(design.colors.validation)
        .with_overlay_shadow(overlay_shadow)
        .with_corner_radius(design.radii.control)
        .with_border_width(design.strokes.hairline)
        .with_slider_track_color(design.colors.slider_track)
        .with_slider_fill_color(design.colors.slider_fill)
        .with_slider_knob_color(design.colors.slider_knob)
        .with_scrollbar_width(design.strokes.scrollbar)
        .with_scrollbar_radius(design.radii.scrollbar)
        // Thumb-only bar: a permanent track strip reads as a stray divider
        // on cards and chrome surfaces. The scheme-correct rest/hover/active
        // thumb ramp comes from the optics-ui base theme.
        .with_scrollbar_track_color(Color::TRANSPARENT)
}

/// The scheme-correct optics-ui base with the resolved text and accent colors.
///
/// Hosts that own the optics-ui context push this onto `Ui::set_theme` when the
/// desktop scheme changes so bare optics-ui widgets — vector icons and anything
/// not explicitly styled — draw on the same tonal side as the design
/// instead of the creation-time dark token set. It deliberately carries no
/// background or border overrides: components supply their own
/// surface materials and only inherit the tonal defaults.
#[must_use]
pub fn application_base(design: &Design) -> Theme {
    let base = if design.is_light() {
        Theme::light()
    } else {
        Theme::dark()
    };
    base.with_fg(design.colors.application_text)
        .with_accent(design.colors.application_accent)
}

/// The scheme-correct widget theme inside the control center's solid surfaces.
#[must_use]
pub fn hud(colors: &crate::ControlCenterColors) -> Theme {
    let base = if colors.is_light() {
        Theme::light()
    } else {
        Theme::dark()
    };
    base.with_bg(colors.surface)
        .with_fg(colors.text)
        .with_accent(colors.accent)
        .with_border(colors.border)
        .with_hover(colors.accent_surface_hover)
        .with_active(colors.accent_surface_hover)
        .with_corner_radius(8.0)
        .with_border_width(0.0)
        .with_slider_track_color(colors.control_track)
        .with_slider_fill_color(colors.accent)
        .with_slider_knob_color(colors.control_knob)
        .with_scrollbar_width(5.0)
        .with_scrollbar_radius(2.5)
        // Thumb-only bar: no permanent track strip. The rest state borrows
        // muted ink so it stays legible over both lifted and recessed cards;
        // dragging uses the shared accent.
        .with_scrollbar_track_color(Color::TRANSPARENT)
        .with_scrollbar_thumb_color(colors.text_muted.with_alpha(96))
        .with_scrollbar_thumb_hover_color(colors.text_muted.with_alpha(150))
        .with_scrollbar_thumb_active_color(colors.accent.with_alpha(170))
}

/// Default feedback for list rows inside the Control Center. Kept
/// whisper-quiet in dark mode because linear-space alpha blending amplifies
/// low alpha over dark recessed surfaces. Button-like controls (quick-toggle
/// tiles, detail switches, action pills, and session buttons) suppress
/// `bg_hover` entirely to stay still on hover; inline icon actions override
/// both washes to stay plateless while retaining the keyboard focus ring.
#[must_use]
pub fn control_center_feedback(colors: &crate::ControlCenterColors) -> optics_ui::Style {
    let hover_alpha = if colors.is_light() { 10 } else { 6 };
    optics_ui::Style::new()
        .with_bg_hover(colors.text.with_alpha(hover_alpha))
        .with_bg_pressed(colors.pressed_overlay)
}

/// Derive the subdued HUD caption theme without changing other tokens.
#[must_use]
pub fn hud_muted(theme: Theme, colors: &crate::ControlCenterColors) -> Theme {
    theme.with_fg(colors.text_muted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_theme_uses_semantic_tokens() {
        let design = Design::dark();
        let theme = menu(Theme::light(), &design);
        assert_eq!(theme.fg(), design.colors.menu_text);
        assert_eq!(theme.border(), design.colors.menu_border);
        assert_eq!(theme.hover(), design.colors.menu_surface_hover);
        assert_eq!(theme.active(), design.colors.menu_surface_active);
    }

    #[test]
    fn application_theme_preserves_the_existing_control_palette() {
        let design = Design::dark();
        let theme = application(&design);
        assert_eq!(theme.bg(), design.colors.application_surface);
        assert_eq!(theme.fg(), design.colors.application_text);
        assert_eq!(theme.accent(), design.colors.application_accent);
        assert_eq!(theme.error(), design.colors.critical);
        assert_eq!(theme.success(), design.colors.validation);
    }

    #[test]
    fn application_theme_follows_the_design_scheme() {
        let design = Design::light();
        let theme = application(&design);
        assert_eq!(theme.bg(), design.colors.application_surface);
        assert_eq!(theme.fg(), design.colors.application_text);
        assert_eq!(theme.accent(), design.colors.application_accent);
        assert_eq!(theme.error(), design.colors.critical);
        assert_eq!(theme.success(), design.colors.validation);
    }

    #[test]
    fn hud_theme_follows_the_control_center_scheme() {
        for colors in [
            crate::ControlCenterColors::dark(),
            crate::ControlCenterColors::light(),
        ] {
            let theme = hud(&colors);
            assert_eq!(theme.fg(), colors.text);
            assert_eq!(theme.bg(), colors.surface);
            assert_eq!(theme.accent(), colors.accent);
            assert_eq!(theme.hover(), colors.accent_surface_hover);
            assert_eq!(hud_muted(theme, &colors).fg(), colors.text_muted);
        }
    }

    /// Optics v0.0.98 treats `transparent` as a literal value: a widget with no
    /// explicit `bg` atom rests on the theme's sunken well. A preset-derived
    /// theme must therefore carry an opaque well, or every text field and
    /// checkbox in the product would paint no surface at all.
    #[test]
    fn application_and_hud_themes_keep_an_opaque_field_well() {
        for design in [Design::dark(), Design::light()] {
            let theme = application(&design);
            assert_ne!(theme.surface_sunken(), Color::TRANSPARENT);
            assert_eq!(theme.surface_sunken().a(), 255);
            assert_eq!(theme.bg().a(), 255);
        }
        for colors in [
            crate::ControlCenterColors::dark(),
            crate::ControlCenterColors::light(),
        ] {
            let theme = hud(&colors);
            assert_ne!(theme.surface_sunken(), Color::TRANSPARENT);
            assert_eq!(theme.surface_sunken().a(), 255);
        }
    }
}
