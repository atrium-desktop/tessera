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

/// Which edge of a callout surface carries its G2-filleted pointer beak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum CalloutBeakSide {
    #[default]
    None = 0,
    Bottom = 1,
    Top = 2,
    Left = 3,
    Right = 4,
}

impl CalloutBeakSide {
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::None),
            1 => Some(Self::Bottom),
            2 => Some(Self::Top),
            3 => Some(Self::Left),
            4 => Some(Self::Right),
            _ => None,
        }
    }
}

/// Optional G2-filleted pointer beak on a floating backdrop body (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CalloutBeak {
    pub side: CalloutBeakSide,
    /// Offset of the beak center along the facing edge, relative to body center.
    pub offset: f32,
    /// Nominal base width of the beak.
    pub width: f32,
    /// Outward protrusion height from the body edge to the rounded tip.
    pub height: f32,
}

/// One chrome body a backdrop-sampling material must fill (ADR-0253).
///
/// Logical output pixels, the space chrome is laid out in. `opacity` is the
/// body's own fade, so the frost beneath it fades with it instead of
/// outliving it as a blurred ghost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropBody {
    pub bounds: Rect,
    pub radius: f32,
    /// Continuous corner curvature blend in `[0.0, 1.0]` (`1.0` = G2 squircle).
    pub curvature: f32,
    pub opacity: f32,
    /// Optional G2-filleted pointer beak attached to one edge of the body.
    pub beak: Option<CalloutBeak>,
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

fn report_backdrop_body(
    design: &Design,
    bounds: Rect,
    radius: f32,
    curvature: f32,
    opacity: f32,
    beak: Option<CalloutBeak>,
) {
    if !design.material.samples_backdrop() || opacity <= 0.0 || bounds.w <= 0.0 || bounds.h <= 0.0 {
        return;
    }
    BACKDROP_BODIES.with(|ledger| {
        if let Some(bodies) = ledger.borrow_mut().as_mut() {
            bodies.push(BackdropBody {
                bounds,
                radius,
                curvature: curvature.clamp(0.0, 1.0),
                opacity: opacity.min(1.0),
                beak,
            });
        }
    });
}

/// Report a G2 callout body (rounded rect + optional pointer beak) to the active
/// [`record_backdrop_bodies`] ledger so backdrop-sampling materials (Frosted,
/// LiquidGlass) evaluate the identical silhouette beneath custom-painted chrome.
pub fn report_backdrop_callout(
    design: &Design,
    bounds: Rect,
    radius: f32,
    curvature: f32,
    opacity: f32,
    beak: Option<CalloutBeak>,
) {
    report_backdrop_body(design, bounds, radius, curvature, opacity, beak);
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

/// The surface body for a semantic [`SurfaceRole`].
///
/// Fill, edge policy (border color and width), and corner radius all come from
/// [`Design::surfaces`], so every chrome body obeys the active `(ColorScheme,
/// Material, Contrast)` triad uniformly.
#[must_use]
pub fn surface(design: &Design, role: SurfaceRole) -> LayoutOpts {
    let style = design.surfaces.for_role(role);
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

/// The body used by compact menus and popovers (`SurfaceRole::Menu`).
#[must_use]
pub fn popover(design: &Design) -> LayoutOpts {
    let style = design.surfaces.for_role(SurfaceRole::Menu);
    LayoutOpts {
        bg: style.body,
        border: style.border,
        border_width: style.border_width,
        corner_radii: CornerRadii::uniform(style.radius),
        padding: Insets::ZERO,
        ..surface_layout()
    }
}

/// The complete body of a floating chrome panel (`SurfaceRole::FloatingPanel`).
#[must_use]
pub fn panel(design: &Design) -> LayoutOpts {
    surface(design, SurfaceRole::FloatingPanel)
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

/// Optics's outer analytic Gaussian shadow expansion around the offset body
/// rect (`1.5 * blur + spread + 2.0`, matching `optics-ui` damage tracking).
const fn shadow_halo_expand(blur: f32, spread: f32) -> f32 {
    1.5 * blur.max(0.0) + spread.max(0.0) + 2.0
}

/// Scalar reach of `role`'s analytic elevation shadow past its body on any
/// side, in logical pixels. Used by components whose damage footprint pads a
/// layout band uniformly (Control Center, Toasts).
#[must_use]
pub fn elevation_halo_reach(design: &Design, role: SurfaceRole) -> f32 {
    if !role.floats() {
        return 0.0;
    }
    let style = design.surfaces.for_role(role);
    if style.shadow_alpha <= 0.0 || style.shadow_blur <= 0.0 {
        return 0.0;
    }
    (shadow_halo_expand(style.shadow_blur, 0.0) + style.shadow_offset_y.abs()).ceil()
}

/// Union of `bounds` and the outer extent of its analytic elevation shadow.
///
/// Matches Optics's actual Gaussian shadow quad expansion so compositor damage
/// bands never clip the outer tail of a floating surface's shadow.
#[must_use]
pub fn elevation_bounds(design: &Design, role: SurfaceRole, bounds: Rect, opacity: f32) -> Rect {
    let shadow = elevation_shadow(design, role, bounds, opacity);
    if shadow.blur <= 0.0 || shadow.color.components().3 == 0 {
        return bounds;
    }
    let reach = shadow_halo_expand(shadow.blur, shadow.spread);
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

/// Multiply the enclosing opacity for a subtree. The exclusive borrow
/// restores the parent on every exit path, including an early return.
#[must_use]
pub fn fade<'a, 'ui>(
    frame: &'a mut optics_ui::Frame<'ui>,
    factor: f32,
) -> impl std::ops::DerefMut<Target = optics_ui::Frame<'ui>> + 'a {
    struct Scope<'a, 'ui> {
        frame: &'a mut optics_ui::Frame<'ui>,
        parent: f32,
    }

    impl<'ui> std::ops::Deref for Scope<'_, 'ui> {
        type Target = optics_ui::Frame<'ui>;
        fn deref(&self) -> &Self::Target {
            self.frame
        }
    }

    impl std::ops::DerefMut for Scope<'_, '_> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            self.frame
        }
    }

    impl Drop for Scope<'_, '_> {
        fn drop(&mut self) {
            self.frame.set_opacity(self.parent);
        }
    }

    let parent = frame.opacity();
    frame.set_opacity(parent * factor.clamp(0.0, 1.0));
    Scope { frame, parent }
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
    mut body: LayoutOpts,
    place: impl FnOnce(&mut optics_ui::Frame),
) {
    if body.shadow.blur <= 0.0 && body.shadow.color == Color::TRANSPARENT {
        // Optics applies the node opacity to both fill and shadow on replay.
        body.shadow = elevation_shadow(design, role, bounds, 1.0);
    }
    report_backdrop_body(
        design,
        bounds,
        body.corner_radii.max_radius(),
        body.corner_curvature,
        frame.opacity(),
        None,
    );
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
    body: LayoutOpts,
    place: impl FnOnce(&mut optics_ui::Frame),
) {
    report_backdrop_body(
        design,
        bounds,
        body.corner_radii.max_radius(),
        body.corner_curvature,
        frame.opacity(),
        None,
    );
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

/// The elevated surface of the Control Center's floating cards (ADR-0176),
/// obeying the shell's active material and contrast edge policy.
#[must_use]
pub fn canvas_panel(design: &Design, colors: &crate::ControlCenterColors) -> LayoutOpts {
    let style = design.surfaces.for_role(SurfaceRole::Sheet);
    let (border, border_width) = if style.border_width > 0.0 {
        (colors.border, style.border_width)
    } else {
        (Color::TRANSPARENT, 0.0)
    };
    LayoutOpts {
        bg: colors.surface,
        border,
        border_width,
        corner_radii: CornerRadii::uniform(style.radius),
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
    fn popover_material_follows_menu_surface_role() {
        let opaque = Design::dark();
        let material = popover(&opaque);
        assert_eq!(material.bg, opaque.colors.popover_surface);
        assert_eq!(material.border, Color::TRANSPARENT);
        assert_eq!(material.border_width, 0.0);
        assert_eq!(material.corner_radii, CornerRadii::uniform(12.0));
        assert_eq!(material.padding, Insets::ZERO);

        let frosted = opaque.with_material(tessera_desktop::settings::Material::Frosted);
        let frosted_popover = popover(&frosted);
        assert_eq!(frosted_popover.border, frosted.colors.popover_border);
        assert_eq!(frosted_popover.border_width, frosted.strokes.hairline);

        let hc = opaque.with_contrast(tessera_desktop::settings::Contrast::High);
        let hc_popover = popover(&hc);
        assert_eq!(hc_popover.border, hc.colors.high_contrast_border);
        assert_eq!(hc_popover.border_width, hc.strokes.hairline);
    }

    #[test]
    fn panel_and_surface_factories_follow_material_and_contrast_policy() {
        let dark = Design::dark();
        let material = panel(&dark);
        let style = dark.surfaces.for_role(SurfaceRole::FloatingPanel);
        assert_eq!(material.bg, style.body);
        assert_eq!(
            material.bg.components().3,
            255,
            "the opaque material is opaque"
        );
        assert_eq!(material.border, Color::TRANSPARENT);
        assert_eq!(material.border_width, 0.0);
        assert_eq!(material.corner_radii, CornerRadii::uniform(18.0));
        assert_eq!(material.cross, Align::Center);

        let dock = surface(&dark, SurfaceRole::Dock);
        assert_eq!(dock.bg, dark.dock.bar_surface_expanded);
        assert_eq!(dock.border_width, 0.0);

        let glass = dark.with_material(tessera_desktop::settings::Material::LiquidGlass);
        assert_eq!(surface(&glass, SurfaceRole::Dock).border_width, 0.0);

        let frosted = dark.with_material(tessera_desktop::settings::Material::Frosted);
        assert_eq!(
            surface(&frosted, SurfaceRole::Dock).border_width,
            frosted.strokes.hairline
        );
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
    fn nested_fades_share_backdrop_opacity_and_restore_the_parent() {
        let design = Design::dark().with_material(tessera_desktop::settings::Material::Frosted);
        let mut ui = optics_ui::Ui::headless().unwrap();
        let input = optics_ui::Input::new((800., 600.), 1. / 60.);
        let (_, bodies) = record_backdrop_bodies(|| {
            ui.frame(&input, |frame| {
                {
                    let frame = &mut *fade(frame, 0.5);
                    place_floating(
                        &mut fade(frame, 0.5),
                        "nested",
                        SurfaceRole::FloatingPanel,
                        &design,
                        body_at(0.),
                        panel(&design),
                        |_| {},
                    );
                    assert_eq!(frame.opacity(), 0.5);
                    place_body(
                        frame,
                        "parent",
                        &design,
                        body_at(200.),
                        panel(&design),
                        |_| {},
                    );
                }
                assert_eq!(frame.opacity(), 1.);
            });
        });
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0].opacity, 0.25);
        assert_eq!(bodies[1].opacity, 0.5);
    }

    #[test]
    fn only_a_backdrop_sampling_material_reports_its_bodies() {
        for material in tessera_desktop::settings::Material::ALL {
            let design = Design::dark().with_material(material);
            let ((), bodies) = record_backdrop_bodies(|| {
                report_backdrop_body(&design, body_at(0.0), 18.0, 0.0, 1.0, None);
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
            report_backdrop_body(&design, body_at(0.0), 18.0, 0.0, 1.0, None);
            report_backdrop_body(&design, body_at(200.0), 12.0, 0.0, 0.0, None);
            report_backdrop_body(&design, body_at(400.0), 12.0, 1.0, 1.5, None);
        });
        assert_eq!(
            bodies,
            vec![
                BackdropBody {
                    bounds: body_at(0.0),
                    radius: 18.0,
                    curvature: 0.0,
                    opacity: 1.0,
                    beak: None,
                },
                BackdropBody {
                    bounds: body_at(400.0),
                    radius: 12.0,
                    curvature: 1.0,
                    opacity: 1.0,
                    beak: None,
                },
            ],
            "a faded-out body casts no frost, and opacity is clamped"
        );
        // Outside a recording a body is drawn and not reported anywhere.
        report_backdrop_body(&design, body_at(0.0), 18.0, 0.0, 1.0, None);
        let ((), after) = record_backdrop_bodies(|| ());
        assert!(after.is_empty(), "no body leaks into the next frame");
    }

    #[test]
    fn a_nested_recording_does_not_steal_the_outer_bodies() {
        let design = Design::dark().with_material(tessera_desktop::settings::Material::LiquidGlass);
        let (inner, outer) = record_backdrop_bodies(|| {
            report_backdrop_body(&design, body_at(0.0), 18.0, 0.0, 1.0, None);
            let ((), inner) = record_backdrop_bodies(|| {
                report_backdrop_body(&design, body_at(200.0), 18.0, 0.0, 1.0, None);
            });
            report_backdrop_body(&design, body_at(400.0), 18.0, 0.0, 1.0, None);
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
        let expected_expand = 1.5 * style.shadow_blur + 2.0;
        assert!((bounds.x - outer.x - expected_expand).abs() < 0.01);
        assert!(
            ((outer.y + outer.h)
                - (bounds.y + bounds.h)
                - (expected_expand + style.shadow_offset_y))
                .abs()
                < 0.01
        );
        assert!(elevation_halo_reach(&design, SurfaceRole::Dock) >= expected_expand);
        assert_eq!(elevation_halo_reach(&design, SurfaceRole::Tile), 0.0);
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
    fn canvas_panel_material_follows_design_edge_policy_in_both_schemes() {
        for design in [Design::dark(), Design::light()] {
            let colors = design.control_center_colors();
            let material = canvas_panel(&design, &colors);
            assert_eq!(material.bg, colors.surface);
            assert_eq!(material.border, Color::TRANSPARENT);
            assert_eq!(material.border_width, 0.0);
            assert_eq!(
                material.corner_radii,
                CornerRadii::uniform(design.radii.panel_lg)
            );
            assert_eq!(material.padding, Insets::ZERO);
            assert_eq!(material.bg.components().3, 255);

            let hc = design.with_contrast(tessera_desktop::settings::Contrast::High);
            let hc_colors = hc.control_center_colors();
            let hc_material = canvas_panel(&hc, &hc_colors);
            assert_eq!(hc_material.border, hc_colors.border);
            assert_eq!(hc_material.border_width, hc.strokes.hairline);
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
