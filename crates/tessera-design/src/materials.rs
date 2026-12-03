//! Pure optics-ui option factories for tessera surface bodies. The material a
//! body is drawn in is resolved into [`Design`] before these run (ADR-0252).
//!
//! The one stateful piece is the backdrop-body ledger (ADR-0253): while a
//! material that samples the backdrop is in effect, every body placed through
//! [`place_floating`] inside [`record_backdrop_bodies`] is reported, so the
//! compositor knows where to draw the blurred capture beneath chrome without
//! each component declaring its geometry a second time.

use std::cell::RefCell;

use optics_ui::{
    Align, Band, Color, CornerRadii, Insets, LayoutOpts, PlaceMode, PlaceOpts, Rect, Shadow,
};

use crate::Design;
use crate::tokens::SurfaceRole;

/// One chrome body a backdrop-sampling material must fill (ADR-0253).
///
/// Logical output pixels, the space chrome is laid out in. `opacity` is the
/// body's own fade, so the frost beneath it fades with it instead of
/// outliving it as a blurred ghost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropBody {
    pub bounds: Rect,
    pub radius: f32,
    pub opacity: f32,
}

thread_local! {
    /// `Some` only inside [`record_backdrop_bodies`]; a body placed outside a
    /// recording (a test, the settings app) is drawn and simply not reported.
    static BACKDROP_BODIES: RefCell<Option<Vec<BackdropBody>>> = const { RefCell::new(None) };
}

/// Run `build` and return the backdrop bodies it placed, in paint order.
///
/// Recordings do not nest: an inner call reports its own bodies and the outer
/// one resumes with what it had. The ledger is restored even if `build`
/// panics, so a failed frame cannot leak bodies into the next one.
pub fn record_backdrop_bodies<R>(build: impl FnOnce() -> R) -> (R, Vec<BackdropBody>) {
    struct Restore(Option<Vec<BackdropBody>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            BACKDROP_BODIES.with(|ledger| *ledger.borrow_mut() = outer);
        }
    }
    let outer = BACKDROP_BODIES.with(|ledger| ledger.borrow_mut().replace(Vec::new()));
    let restore = Restore(outer);
    let result = build();
    let bodies = BACKDROP_BODIES
        .with(|ledger| ledger.borrow_mut().take())
        .unwrap_or_default();
    drop(restore);
    (result, bodies)
}

fn report_backdrop_body(design: &Design, bounds: Rect, radius: f32, opacity: f32) {
    if !design.material.samples_backdrop() || opacity <= 0.0 || bounds.w <= 0.0 || bounds.h <= 0.0 {
        return;
    }
    BACKDROP_BODIES.with(|ledger| {
        if let Some(bodies) = ledger.borrow_mut().as_mut() {
            bodies.push(BackdropBody {
                bounds,
                radius,
                opacity: opacity.min(1.0),
            });
        }
    });
}

/// Base layout for absolutely-placed tessera surfaces.
///
/// Preserves the defaults of the retired optics-ui `OverlayOpts` (4px child gap,
/// 6px padding) that the materials below were tuned against; the
/// [`LayoutOpts`] default of zero gap and padding would silently compact
/// every migrated surface.
#[must_use]
pub fn surface_layout() -> LayoutOpts {
    LayoutOpts {
        gap: 4.0,
        padding: Insets::all(6.0),
        ..Default::default()
    }
}

/// Persistent chrome-band placement for a surface that stays on screen every
/// frame — the ADR-0060 replacement for the retired `Frame::layer`. `rect` is
/// the top-left position plus a minimum extent; the surface grows to fit its
/// body. The body always builds: there is no open/close state and no
/// dismissal.
#[must_use]
pub fn chrome_place(rect: Rect, layout: LayoutOpts) -> PlaceOpts {
    PlaceOpts {
        band: Band::Chrome,
        mode: PlaceMode::Exact,
        rect,
        transient: false,
        layout,
        ..Default::default()
    }
}

/// The flat material used by compact menus and popovers.
#[must_use]
pub fn popover(design: &Design) -> LayoutOpts {
    LayoutOpts {
        bg: design.colors.popover_surface,
        border: design.colors.popover_border,
        border_width: design.strokes.hairline,
        corner_radii: CornerRadii::uniform(design.radii.popover),
        padding: Insets::ZERO,
        ..surface_layout()
    }
}

/// The complete body of a floating chrome panel.
///
/// This is the whole surface — fill, hairline, corners — because the
/// compositor no longer draws a material beneath chrome. A panel's cost is one
/// rounded-rect fill; there is no capture to sample and no shader to run, which
/// is what lets chrome sit on screen at a steady frame time.
#[must_use]
pub fn panel(design: &Design) -> LayoutOpts {
    let style = design.surfaces.for_role(SurfaceRole::FloatingPanel);
    LayoutOpts {
        bg: style.body,
        border: style.border,
        border_width: style.border_width,
        corner_radii: CornerRadii::uniform(style.radius),
        padding: Insets::ZERO,
        cross: Align::Center,
        ..surface_layout()
    }
}

/// Analytic elevation shadow for a floating body (Optics v0.0.92, ADR-0180).
///
/// Optics paints the shadow directly beneath the body's rounded-rect
/// silhouette with no offscreen pass and includes its halo in UI damage
/// tracking. Reach is capped by the body's own thickness so a thin capsule
/// (such as a 4 px collapsed dock) casts a contact shadow rather than a wide
/// ring around itself.
///
/// Returns [`Shadow::NONE`] for a role that does not float or a body faded to
/// zero opacity.
#[must_use]
pub fn elevation_shadow(design: &Design, role: SurfaceRole, bounds: Rect, opacity: f32) -> Shadow {
    if !role.floats() {
        return Shadow::NONE;
    }
    let style = design.surfaces.for_role(role);
    if style.shadow_alpha <= 0.0 || style.shadow_blur <= 0.0 || opacity <= 0.0 {
        return Shadow::NONE;
    }
    let thickness = bounds.w.min(bounds.h);
    if thickness <= 0.0 {
        return Shadow::NONE;
    }
    let reach_scale = (thickness * 0.5 / style.shadow_blur).min(1.0);
    let blur = style.shadow_blur * reach_scale;
    let offset_y = style.shadow_offset_y * reach_scale;
    let alpha = (style.shadow_alpha * opacity * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    if alpha == 0 {
        return Shadow::NONE;
    }
    Shadow::new(
        0.0,
        offset_y,
        blur,
        0.0,
        design.colors.shadow_ink.with_alpha(alpha),
    )
}

/// Union of `bounds` and the outer extent of its analytic elevation shadow.
///
/// Used by chrome components that report their own compositor damage band.
#[must_use]
pub fn elevation_bounds(design: &Design, role: SurfaceRole, bounds: Rect, opacity: f32) -> Rect {
    let shadow = elevation_shadow(design, role, bounds, opacity);
    if shadow.blur <= 0.0 || shadow.color.components().3 == 0 {
        return bounds;
    }
    let reach = shadow.blur + shadow.spread.max(0.0);
    let sx0 = bounds.x + shadow.offset_x - reach;
    let sy0 = bounds.y + shadow.offset_y - reach;
    let sx1 = bounds.x + bounds.w + shadow.offset_x + reach;
    let sy1 = bounds.y + bounds.h + shadow.offset_y + reach;
    let x0 = bounds.x.min(sx0);
    let y0 = bounds.y.min(sy0);
    let x1 = (bounds.x + bounds.w).max(sx1);
    let y1 = (bounds.y + bounds.h).max(sy1);
    Rect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

/// Place a floating body together with its analytic elevation shadow.
///
/// Attaches [`elevation_shadow`] directly onto `body.shadow` (unless the
/// caller already supplied an explicit shadow), so Optics draws the halo under
/// the body's exact rounded-rect silhouette with no extra scene nodes.
///
/// Under a backdrop-sampling material the body is also reported to the
/// active [`record_backdrop_bodies`] ledger, which is how the compositor
/// learns where its frost goes.
pub fn place_floating(
    frame: &mut optics_ui::Frame,
    id: &str,
    role: SurfaceRole,
    design: &Design,
    bounds: Rect,
    opacity: f32,
    mut body: LayoutOpts,
    place: impl FnOnce(&mut optics_ui::Frame),
) {
    if body.shadow.blur <= 0.0 && body.shadow.color == Color::TRANSPARENT {
        body.shadow = elevation_shadow(design, role, bounds, opacity);
    }
    report_backdrop_body(design, bounds, body.corner_radii.max_radius(), opacity);
    frame.place(id, &chrome_place(bounds, body), place);
}

/// Place a chrome body that casts no elevation halo: a menu, a tray popover,
/// the screenshot loupe.
///
/// Like [`place_floating`], it reports the body to an active
/// [`record_backdrop_bodies`] ledger, so the body is drawn in the shell's
/// material, glass included. Placing a body with a bare `frame.place` gives it
/// the material's tint without the frost beneath it.
pub fn place_body(
    frame: &mut optics_ui::Frame,
    id: &str,
    design: &Design,
    bounds: Rect,
    opacity: f32,
    body: LayoutOpts,
    place: impl FnOnce(&mut optics_ui::Frame),
) {
    report_backdrop_body(design, bounds, body.corner_radii.max_radius(), opacity);
    frame.place(id, &chrome_place(bounds, body), place);
}

/// Interaction emphasis for content nested inside an existing panel body.
///
/// This is a foreground wash, not another surface. Selection reads through
/// luminance against the parent body; it never creates an outline, a second
/// body, or an accent tint.
#[must_use]
pub fn selection(design: &Design, selected: bool) -> LayoutOpts {
    LayoutOpts {
        bg: if selected {
            design.selection.selected_tint
        } else {
            design.selection.hover_tint
        },
        border: Color::TRANSPARENT,
        border_width: 0.0,
        corner_radii: CornerRadii::uniform(design.radii.control),
        padding: Insets::ZERO,
        ..surface_layout()
    }
}

/// Base material for settings and system-management cards.
///
/// Callers add component-specific geometry through struct update syntax.
#[must_use]
pub fn card(design: &Design) -> LayoutOpts {
    LayoutOpts {
        bg: design.colors.card_surface,
        corner_radii: CornerRadii::uniform(design.radii.card),
        ..Default::default()
    }
}

/// The opaque elevated surface of the control center's own canvas (ADR-0176).
#[must_use]
pub fn canvas_panel(colors: &crate::ControlCenterColors) -> LayoutOpts {
    LayoutOpts {
        bg: colors.surface,
        border: colors.border,
        border_width: 1.0,
        corner_radii: CornerRadii::uniform(16.0),
        padding: Insets::ZERO,
        ..surface_layout()
    }
}

/// A modal's full-output veil, painted in the chrome band beneath the modal
/// panel.
///
/// A modal dims the whole output so its panel reads as the only live surface.
/// This is a flat fill at the output's extent — there is no backdrop material
/// to blend into, so the veiling is exactly one rounded-rect draw whose alpha
/// the caller drains through `opacity` as the modal leaves.
#[must_use]
pub fn modal_scrim(design: &Design, opacity: f32) -> LayoutOpts {
    let opacity = opacity.clamp(0.0, 1.0);
    LayoutOpts {
        bg: design.colors.modal_scrim.with_alpha(
            (f32::from(design.colors.modal_scrim.components().3) * opacity).round() as u8,
        ),
        border: Color::TRANSPARENT,
        border_width: 0.0,
        corner_radii: CornerRadii::ZERO,
        padding: Insets::ZERO,
        ..surface_layout()
    }
}

/// An invisible container used purely as a layout anchor for its children —
/// the fully-transparent layer the modal prompts (secret, confirm,
/// capability, battery, app picker) stack their painted surfaces on.
#[must_use]
pub fn transparent() -> LayoutOpts {
    LayoutOpts {
        bg: Color::TRANSPARENT,
        padding: Insets::ZERO,
        ..surface_layout()
    }
}

/// A fixed-size invisible container. Callers that center their children
/// (launcher icons) layer `cross: Align::Center` on top through struct
/// update syntax.
#[must_use]
pub fn sized(width: f32, height: f32) -> LayoutOpts {
    LayoutOpts {
        width,
        height,
        ..Default::default()
    }
}

/// A fixed-size container that paints a rounded `bg` — the reliable
/// filled-rect primitive (optics-ui paints a container's background at its solved
/// size).
#[must_use]
pub fn sized_fill(width: f32, height: f32, color: Color, radius: f32) -> LayoutOpts {
    LayoutOpts {
        width,
        height,
        bg: color,
        corner_radii: CornerRadii::uniform(radius),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use optics_ui::Color;

    use super::*;

    #[test]
    fn popover_material_preserves_the_existing_surface_values() {
        let material = popover(&Design::dark());
        let colors = Design::dark().colors;
        // A popover is a flat body: near-opaque so it reads over any content
        // without a backdrop effect to lean on.
        assert_eq!(material.bg, colors.popover_surface);
        assert_eq!(material.border, colors.popover_border);
        assert_eq!(material.border_width, 1.0);
        assert_eq!(material.corner_radii, CornerRadii::uniform(12.0));
        assert_eq!(material.padding, Insets::ZERO);
    }

    #[test]
    fn panel_material_carries_the_whole_flat_body() {
        let dark = Design::dark();
        let material = panel(&dark);
        let style = dark.surfaces.for_role(SurfaceRole::FloatingPanel);
        assert_eq!(material.bg, style.body);
        assert_eq!(
            material.bg.components().3,
            255,
            "the opaque material is opaque"
        );
        assert_eq!(material.border, style.border);
        assert_eq!(material.border_width, dark.strokes.hairline);
        assert_eq!(material.corner_radii, CornerRadii::uniform(18.0));
        assert_eq!(material.cross, Align::Center);
    }

    fn body_at(x: f32) -> Rect {
        Rect {
            x,
            y: 10.0,
            w: 120.0,
            h: 48.0,
        }
    }

    #[test]
    fn only_a_backdrop_sampling_material_reports_its_bodies() {
        for material in tessera_desktop::settings::Material::ALL {
            let design = Design::dark().with_material(material);
            let ((), bodies) = record_backdrop_bodies(|| {
                report_backdrop_body(&design, body_at(0.0), 18.0, 1.0);
            });
            assert_eq!(
                bodies.len(),
                usize::from(material.samples_backdrop()),
                "{material:?}"
            );
        }
    }

    #[test]
    fn a_recording_reports_visible_bodies_in_paint_order_and_nothing_after() {
        let design = Design::dark().with_material(tessera_desktop::settings::Material::Frosted);
        let ((), bodies) = record_backdrop_bodies(|| {
            report_backdrop_body(&design, body_at(0.0), 18.0, 1.0);
            report_backdrop_body(&design, body_at(200.0), 12.0, 0.0);
            report_backdrop_body(&design, body_at(400.0), 12.0, 1.5);
        });
        assert_eq!(
            bodies,
            vec![
                BackdropBody {
                    bounds: body_at(0.0),
                    radius: 18.0,
                    opacity: 1.0
                },
                BackdropBody {
                    bounds: body_at(400.0),
                    radius: 12.0,
                    opacity: 1.0
                },
            ],
            "a faded-out body casts no frost, and opacity is clamped"
        );
        // Outside a recording a body is drawn and not reported anywhere.
        report_backdrop_body(&design, body_at(0.0), 18.0, 1.0);
        let ((), after) = record_backdrop_bodies(|| ());
        assert!(after.is_empty(), "no body leaks into the next frame");
    }

    #[test]
    fn a_nested_recording_does_not_steal_the_outer_bodies() {
        let design = Design::dark().with_material(tessera_desktop::settings::Material::LiquidGlass);
        let (inner, outer) = record_backdrop_bodies(|| {
            report_backdrop_body(&design, body_at(0.0), 18.0, 1.0);
            let ((), inner) = record_backdrop_bodies(|| {
                report_backdrop_body(&design, body_at(200.0), 18.0, 1.0);
            });
            report_backdrop_body(&design, body_at(400.0), 18.0, 1.0);
            inner
        });
        assert_eq!(inner.len(), 1);
        assert_eq!(outer.len(), 2);
    }

    #[test]
    fn elevation_shadow_is_analytic_and_neutral() {
        let design = Design::dark();
        let style = design.surfaces.for_role(SurfaceRole::Dock);
        let bounds = Rect {
            x: 100.0,
            y: 900.0,
            w: 200.0,
            h: 60.0,
        };
        let shadow = elevation_shadow(&design, SurfaceRole::Dock, bounds, 1.0);
        assert!((shadow.blur - style.shadow_blur).abs() < 0.001);
        assert!((shadow.offset_y - style.shadow_offset_y).abs() < 0.001);
        let (r, g, b, alpha) = shadow.color.components();
        assert!(alpha > 0, "floating body casts a visible analytic shadow");
        assert_eq!((r, g, b), (0, 0, 0), "dark shadow is neutral black");
        let outer = elevation_bounds(&design, SurfaceRole::Dock, bounds, 1.0);
        assert!(outer.w > bounds.w && outer.h > bounds.h);
    }

    #[test]
    fn elevation_shadow_is_absent_for_a_role_that_does_not_float() {
        let design = Design::dark();
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            w: 40.0,
            h: 40.0,
        };
        assert_eq!(
            elevation_shadow(&design, SurfaceRole::Tile, bounds, 1.0),
            Shadow::NONE,
            "a tile sits on a panel canvas and must not cast"
        );
        assert_eq!(
            elevation_shadow(&design, SurfaceRole::Dock, bounds, 0.0),
            Shadow::NONE,
            "a body faded to nothing casts nothing"
        );
        assert_eq!(
            elevation_bounds(&design, SurfaceRole::Tile, bounds, 1.0),
            bounds
        );
    }

    /// A body thinner than twice the nominal blur cannot own the full reach.
    ///
    /// The dock's resting capsule is 4 px tall; capping blur and offset in
    /// proportion keeps it a contact shadow rather than a wide ring.
    #[test]
    fn a_thin_body_casts_a_contact_shadow_instead_of_a_ring() {
        let design = Design::dark();
        let style = design.surfaces.for_role(SurfaceRole::Dock);
        let capsule = Rect {
            x: 880.0,
            y: 1054.0,
            w: 140.0,
            h: 4.0,
        };
        let shadow = elevation_shadow(&design, SurfaceRole::Dock, capsule, 1.0);
        assert!(
            shadow.blur <= capsule.h * 0.5 + f32::EPSILON,
            "a 4 px capsule cannot carry a {} px blur",
            shadow.blur
        );
        assert!(shadow.blur < style.shadow_blur, "the reach is capped");
        // A body past the cap keeps the role's full reach.
        let bar = Rect {
            x: 400.0,
            y: 980.0,
            w: 1120.0,
            h: 74.0,
        };
        let full = elevation_shadow(&design, SurfaceRole::Dock, bar, 1.0);
        assert!((full.blur - style.shadow_blur).abs() < 0.001);
    }

    #[test]
    fn selection_is_neutral_and_never_draws_an_outline() {
        let design = Design::dark();
        let hover = selection(&design, false);
        let selected = selection(&design, true);
        assert_eq!(hover.bg, design.selection.hover_tint);
        assert_eq!(selected.bg, design.selection.selected_tint);
        assert_eq!(hover.border, Color::TRANSPARENT);
        assert_eq!(hover.border_width, 0.0);
        assert_eq!(
            hover.corner_radii,
            CornerRadii::uniform(design.radii.control)
        );
    }

    #[test]
    fn card_material_leaves_component_geometry_unset() {
        let design = Design::dark();
        let material = card(&design);
        assert_eq!(material.bg, design.colors.card_surface);
        assert_eq!(material.corner_radii, CornerRadii::uniform(16.0));
        assert_eq!(material.width, 0.0);
        assert_eq!(material.min_height, 0.0);
    }

    #[test]
    fn canvas_panel_material_is_opaque_in_both_schemes() {
        for colors in [
            crate::ControlCenterColors::dark(),
            crate::ControlCenterColors::light(),
        ] {
            let material = canvas_panel(&colors);
            assert_eq!(material.bg, colors.surface);
            assert_eq!(material.border, colors.border);
            assert_eq!(material.border_width, 1.0);
            assert_eq!(material.corner_radii, CornerRadii::uniform(16.0));
            assert_eq!(material.padding, Insets::ZERO);
            assert_eq!(material.bg.components().3, 255);
        }
    }

    #[test]
    fn transparent_material_paints_nothing_and_keeps_surface_spacing() {
        let material = transparent();
        assert_eq!(material.bg, Color::TRANSPARENT);
        assert_eq!(material.border, Color::TRANSPARENT);
        assert_eq!(material.border_width, 0.0);
        assert_eq!(material.corner_radii, CornerRadii::ZERO);
        assert_eq!(material.padding, Insets::ZERO);
        assert_eq!(material.gap, surface_layout().gap);
    }

    #[test]
    fn sized_helpers_fix_extent_without_painting() {
        let material = sized(24.0, 12.0);
        assert_eq!(material.width, 24.0);
        assert_eq!(material.height, 12.0);
        assert_eq!(material.bg, Color::TRANSPARENT);

        let fill = Design::dark().colors.menu_surface_hover;
        let filled = sized_fill(8.0, 8.0, fill, 4.0);
        assert_eq!(filled.width, 8.0);
        assert_eq!(filled.height, 8.0);
        assert_eq!(filled.bg, fill);
        assert_eq!(filled.corner_radii, CornerRadii::uniform(4.0));
    }
}
