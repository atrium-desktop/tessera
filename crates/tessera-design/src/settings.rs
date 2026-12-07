//! Design tokens of the standalone Settings application (ADR-0295).
//!
//! Settings is an opaque application window, not chrome over the desktop, so
//! it does not use the glass product surfaces. Its colors are one tonal ramp,
//! mirrored between schemes, in the shape of the Optics showcase design
//! system: the canvas lowest, the navigation rail one step above it, cards
//! above the rail, controls one plane above the card they rest on, and
//! transient surfaces (menus, the apply bar) above everything.
//!
//! Washes, borders, and dividers are opaque colors precomputed against the
//! surface they sit on rather than translucent overlays: Optics blends in
//! linear light, where a small alpha reads far stronger than the same alpha
//! in sRGB, and a translucent hairline turns into a heavy rule.

use optics_ui::{Color, Shadow, Theme};

use crate::Design;

/// Identity hue of a settings page, drawn behind its glyph in the page
/// header. Presentation metadata only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageTint {
    Blue,
    Indigo,
    Purple,
    Pink,
    Orange,
    Green,
    Teal,
    Graphite,
}

impl PageTint {
    pub const ALL: [PageTint; 8] = [
        PageTint::Blue,
        PageTint::Indigo,
        PageTint::Purple,
        PageTint::Pink,
        PageTint::Orange,
        PageTint::Green,
        PageTint::Teal,
        PageTint::Graphite,
    ];
}

/// Spacing, geometry, and layout constants of the Settings window, in
/// logical px at 1× text scale. Geometry that holds text grows with the
/// accessibility text scale; the Settings kit applies that factor.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SettingsMetrics {
    /// The 8 px spacing scale with its 4 px half step.
    pub space_xs: f32,
    pub space_sm: f32,
    pub space_md: f32,
    pub space_lg: f32,
    pub space_xl: f32,
    pub space_xxl: f32,
    pub card_radius: f32,
    pub control_radius: f32,
    /// Height of a button, menu trigger, field, or segmented control.
    pub control_height: f32,
    /// Width of a trailing menu trigger.
    pub choice_width: f32,
    /// Width of a trailing text field.
    pub field_width: f32,
    pub row_min_height: f32,
    pub row_pad_x: f32,
    pub row_pad_y: f32,
    pub row_gap: f32,
    /// Optical hang: prose above and below a card sits this far inside its
    /// edge so the rounded corner and the text's side bearing read aligned.
    pub hang: f32,
    /// Narrowest gutter of a slider's end marks.
    pub slider_end_min: f32,
    pub sidebar_width: f32,
    pub sidebar_pad: f32,
    pub nav_row_height: f32,
    /// Below this window width the sidebar becomes a top bar.
    pub compact_breakpoint: f32,
    /// The page column never stretches past a comfortable measure.
    pub page_max_width: f32,
    pub page_gutter: f32,
    pub page_gutter_compact: f32,
    pub page_tile: f32,
}

impl SettingsMetrics {
    pub const STANDARD: SettingsMetrics = SettingsMetrics {
        space_xs: 4.0,
        space_sm: 8.0,
        space_md: 12.0,
        space_lg: 16.0,
        space_xl: 24.0,
        space_xxl: 32.0,
        card_radius: 12.0,
        control_radius: 8.0,
        control_height: 30.0,
        choice_width: 200.0,
        field_width: 240.0,
        row_min_height: 48.0,
        row_pad_x: 16.0,
        row_pad_y: 11.0,
        row_gap: 16.0,
        hang: 4.0,
        slider_end_min: 32.0,
        sidebar_width: 236.0,
        sidebar_pad: 10.0,
        nav_row_height: 32.0,
        compact_breakpoint: 640.0,
        page_max_width: 680.0,
        page_gutter: 32.0,
        page_gutter_compact: 20.0,
        page_tile: 44.0,
    };
}

impl Default for SettingsMetrics {
    fn default() -> Self {
        Self::STANDARD
    }
}

pub use crate::colors::SettingsColors;

impl SettingsColors {
    /// A soft wash of a status hue for a callout body or edge.
    #[must_use]
    pub fn wash(&self, color: Color, strong: bool) -> Color {
        let alpha = match (self.light, strong) {
            (true, false) => 22,
            (false, false) => 30,
            (true, true) => 70,
            (false, true) => 80,
        };
        color.with_alpha(alpha)
    }

    /// Shadow under a floating surface (menus, the apply bar).
    #[must_use]
    pub fn float_shadow(&self) -> Shadow {
        Shadow::new(0.0, 8.0, 24.0, 0.0, self.shadow)
    }

    /// The whole optics-ui theme of the Settings window.
    ///
    /// Every token a stock widget reads is mapped here: overriding only the
    /// background and accent leaves stock hover, press, well, and scrollbar
    /// tones in place, and the window then speaks two design languages.
    #[must_use]
    pub fn theme(&self, design: &Design) -> Theme {
        let metrics = SettingsMetrics::STANDARD;
        crate::themes::application(design)
            .with_bg(self.canvas)
            .with_fg(self.text)
            .with_accent(self.accent)
            .with_border(self.control_border)
            .with_hover(self.control_hover)
            .with_active(self.control_pressed)
            .with_surface(self.card)
            .with_surface_sunken(self.sunken)
            .with_surface_elevated(self.elevated)
            .with_disabled(self.text_tertiary)
            .with_error(self.critical)
            .with_success(self.success)
            .with_warning(self.warning)
            .with_overlay_shadow(self.float_shadow())
            .with_corner_radius(metrics.control_radius)
            .with_slider_track_color(self.slider_track)
            .with_slider_fill_color(self.accent)
            .with_slider_knob_color(self.slider_knob)
            .with_scrollbar_thumb_color(self.scrollbar_thumb)
            .with_scrollbar_thumb_hover_color(self.scrollbar_thumb.with_alpha(110))
            .with_scrollbar_thumb_active_color(self.scrollbar_thumb.with_alpha(150))
            .with_scrollbar_track_color(Color::TRANSPARENT)
    }
}

#[cfg(test)]
mod tests {
    use tessera_desktop::settings::Contrast;

    use super::*;

    /// Relative luminance of an sRGB color, for ordering planes.
    fn luma(color: Color) -> f32 {
        0.2126 * f32::from(color.r())
            + 0.7152 * f32::from(color.g())
            + 0.0722 * f32::from(color.b())
    }

    #[test]
    fn dark_planes_rise_from_canvas_to_control() {
        let c = SettingsColors::for_design(&Design::dark(), Contrast::Normal);
        assert!(luma(c.canvas) < luma(c.rail));
        assert!(luma(c.rail) < luma(c.card));
        assert!(luma(c.card) < luma(c.control));
        assert!(luma(c.sunken) < luma(c.card));
    }

    #[test]
    fn light_cards_lift_off_the_canvas() {
        let c = SettingsColors::for_design(&Design::light(), Contrast::Normal);
        assert!(c.light);
        assert!(luma(c.rail) < luma(c.canvas));
        assert!(luma(c.canvas) < luma(c.card));
        assert!(luma(c.sunken) < luma(c.card));
    }

    #[test]
    fn boundaries_and_washes_are_opaque() {
        // Linear-light blending turns a translucent hairline into a heavy
        // rule; every precomputed boundary must stay opaque.
        for design in [Design::dark(), Design::light()] {
            for contrast in [Contrast::Normal, Contrast::High] {
                let c = SettingsColors::for_design(&design, contrast);
                for color in [
                    c.card_border,
                    c.divider,
                    c.control_border,
                    c.nav_selected,
                    c.nav_hover,
                    c.nav_pressed,
                    c.switch_track,
                    c.slider_track,
                ] {
                    assert_eq!(color.a(), 255);
                }
                for tint in PageTint::ALL {
                    assert_eq!(c.tint(tint).a(), 255);
                }
            }
        }
    }

    #[test]
    fn high_contrast_strengthens_edges_and_secondary_text() {
        for design in [Design::dark(), Design::light()] {
            let normal = SettingsColors::for_design(&design, Contrast::Normal);
            let high = SettingsColors::for_design(&design, Contrast::High);
            let card = luma(normal.card);
            assert!((luma(high.divider) - card).abs() > (luma(normal.divider) - card).abs());
            let text = luma(normal.text);
            assert!(
                (luma(high.text_secondary) - text).abs()
                    < (luma(normal.text_secondary) - text).abs()
            );
            assert!(high.high_contrast && !normal.high_contrast);
        }
    }
}
