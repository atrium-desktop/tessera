use tessera_shell::callout::{
    CalloutLayout, callout_damage_bounds, effective_beak_height, layout_callout, place_callout,
};

use super::*;

/// G2 corner radius of the macOS-style Dock hover name bubble.
pub(super) const TOOLTIP_CORNER_RADIUS: f32 = 8.0;
/// Slightly taller bubble on Left/Right docks so the horizontal beak keeps a
/// crisp un-squashed pointer between the two G2 corners.
const TOOLTIP_VERTICAL_HEIGHT: f32 = 32.0;

/// Resolve the macOS hover name callout geometry (body + G2-filleted beak)
/// once so foreground painting, backdrop frost/glass, and damage tracking use
/// identical geometry.
pub(super) fn tooltip_layout(
    frame: &mut Frame,
    design: &Design,
    label: &str,
    owner: Rect,
    display: (f32, f32),
    side: PopupSide,
) -> CalloutLayout {
    let label = ellipsize(frame, label, design.typography.label, 224.0 - 24.0);
    let text = frame.measure_text(&label, design.typography.label);
    let width = (text.width + 24.0).clamp(54.0, 224.0);
    let height = match side {
        PopupSide::Left | PopupSide::Right => TOOLTIP_VERTICAL_HEIGHT,
        PopupSide::Above | PopupSide::Below => TOOLTIP_HEIGHT,
    };
    let edge_span = match side {
        PopupSide::Left | PopupSide::Right => height,
        PopupSide::Above | PopupSide::Below => width,
    };
    let beak_h = effective_beak_height(edge_span, TOOLTIP_CORNER_RADIUS, TOOLTIP_BEAK_HEIGHT);
    let gap = TOOLTIP_GAP + beak_h;
    let body = match side {
        PopupSide::Above => {
            let x = (owner.x + owner.w * 0.5 - width * 0.5)
                .clamp(8.0, (display.0 - width - 8.0).max(8.0));
            let y = (owner.y - gap - height).max(8.0);
            Rect {
                x,
                y,
                w: width,
                h: height,
            }
        }
        PopupSide::Below => {
            let x = (owner.x + owner.w * 0.5 - width * 0.5)
                .clamp(8.0, (display.0 - width - 8.0).max(8.0));
            let y = (owner.y + owner.h + gap).min((display.1 - height - 8.0).max(8.0));
            Rect {
                x,
                y,
                w: width,
                h: height,
            }
        }
        PopupSide::Right | PopupSide::Left => {
            let x = if side == PopupSide::Right {
                (owner.x + owner.w + gap).min((display.0 - width - 8.0).max(8.0))
            } else {
                (owner.x - gap - width).max(8.0)
            };
            let y = (owner.y + owner.h * 0.5 - height * 0.5)
                .clamp(8.0, (display.1 - height - 8.0).max(8.0));
            Rect {
                x,
                y,
                w: width,
                h: height,
            }
        }
    };
    layout_callout(
        body,
        owner,
        side,
        TOOLTIP_CORNER_RADIUS,
        TOOLTIP_BEAK_WIDTH,
        TOOLTIP_BEAK_HEIGHT,
    )
}

/// Paint a macOS-style callout label bubble (G2 squircle corners + smooth
/// concave-filleted beak pointing at the owning Dock icon).
pub(super) fn render_tooltip(
    frame: &mut Frame,
    id: &str,
    design: &Design,
    label: &str,
    layout: CalloutLayout,
    alpha: f32,
) -> Rect {
    let label = ellipsize(
        frame,
        label,
        design.typography.label,
        (layout.body.w - 24.0).max(0.0),
    );
    let original = frame.theme();
    frame.set_theme(original.with_fg(design.colors.menu_text));
    let frame = &mut *tessera_design::materials::fade(frame, alpha);
    place_callout(
        frame,
        id,
        tessera_design::SurfaceRole::Tooltip,
        design,
        layout,
        TOOLTIP_CORNER_RADIUS,
        |frame| {
            frame
                .row()
                .with_opts(&LayoutOpts {
                    width: layout.body.w,
                    height: layout.body.h,
                    align: Align::Center,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|frame| {
                    frame.label_with(
                        &label,
                        &optics_ui::LabelOpts {
                            size: design.typography.label,
                            ..Default::default()
                        },
                    )
                });
        },
    );
    frame.set_theme(original);

    callout_damage_bounds(design, tessera_design::SurfaceRole::Tooltip, layout, alpha)
}
