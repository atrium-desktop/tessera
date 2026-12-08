//! Scene colors keyed by the resolved desktop color scheme.
//!
//! The values live in `tessera_design` (`Design::scene`) so every scene tone
//! has exactly one source of truth; these accessors convert the tokens into
//! the packed forms the render passes consume. `System` resolves inside
//! `Design::for_scheme` through [`ColorScheme::or_dark`].

use tessera_desktop::settings::ColorScheme;

fn scene(scheme: ColorScheme) -> tessera_design::SceneColors {
    tessera_design::Design::for_scheme(scheme).scene
}

/// Opaque base behind every composited pixel: the dark desktop tone, or the
/// light appearance's surface gray.
pub(super) fn clear_color(scheme: ColorScheme) -> u32 {
    scene(scheme).clear_color.raw()
}

/// Base RGB of the overview scrim; the caller scales its alpha by the
/// overview's reveal progress.
pub(super) fn overview_scrim(scheme: ColorScheme) -> (u8, u8, u8) {
    let (r, g, b, _) = scene(scheme).overview_scrim.components();
    (r, g, b)
}

/// Top Spaces rail shelf fill and bottom hairline divider, sourced from
/// `Design::for_scheme(scheme)` (`SurfaceRole::FloatingPanel`) and faded by
/// `progress`.
pub(super) fn overview_rail_shelf(scheme: ColorScheme, progress: f32) -> (u32, u32) {
    let t = progress.clamp(0.0, 1.0);
    let design = tessera_design::Design::for_scheme(scheme);
    let style = design
        .surfaces
        .for_role(tessera_design::SurfaceRole::FloatingPanel);
    let shelf = style
        .body
        .with_alpha((f32::from(style.body.a()) * 0.78 * t).round() as u8)
        .raw();
    let divider = style
        .border
        .with_alpha((f32::from(style.border.a()) * t).round() as u8)
        .raw();
    (shelf, divider)
}

/// Overview outer drop-shadow ink, sourced from `Design::colors.shadow_ink`.
pub(super) fn overview_shadow_color(scheme: ColorScheme, alpha: u8) -> u32 {
    tessera_design::Design::for_scheme(scheme)
        .colors
        .shadow_ink
        .with_alpha(alpha)
        .raw()
}

/// Base RGB of the window-switcher scrim; the caller scales its alpha by the
/// switcher's visibility.
pub(super) fn window_switcher_scrim(scheme: ColorScheme) -> (u8, u8, u8) {
    let (r, g, b, _) = scene(scheme).window_switcher_scrim.components();
    (r, g, b)
}

/// Opaque base of an Interaction Domain capture, visible wherever the domain
/// has no client pixels.
pub(super) fn interaction_domain_clear(scheme: ColorScheme) -> u32 {
    scene(scheme).interaction_domain_clear.raw()
}

#[cfg(test)]
mod tests;
