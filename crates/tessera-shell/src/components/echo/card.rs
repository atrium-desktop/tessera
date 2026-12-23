//! Shared content, materials and overflow treatment for both presenters.
use super::layout::{PEEK, Stack};
use crate::component::{IconSet, ellipsize};
use optics_ui::{Align, CornerRadii, Frame, Insets, LabelOpts, LayoutOpts, Rect};
use tessera_design::{Design, SurfaceRole, icons::Glyph, materials, themes};
use tessera_desktop::notify::Notification;

impl Stack {
    fn backs(
        self,
        f: &mut Frame,
        design: &Design,
        rect: Rect,
        id: &str,
        remaining: usize,
        upward: bool,
    ) {
        let hud = design.control_center_colors();
        let step = PEEK.min((self.height - rect.h).max(0.0) / self.layers.max(1) as f32);
        for layer in (1..=self.layers.min(remaining)).rev() {
            let inset = layer as f32 * 12.0;
            let back = Rect {
                x: rect.x + inset,
                y: rect.y + if upward { -step } else { step } * layer as f32,
                w: (rect.w - inset * 2.0).max(1.0),
                h: rect.h,
            };
            let body = LayoutOpts {
                bg: hud.surface.lerp(hud.text_muted, 0.14 * layer as f32),
                corner_radii: CornerRadii::uniform(19.0),
                ..materials::canvas_panel(design, &hud)
            };
            f.place(
                &format!("{id}-back-{layer}"),
                &materials::chrome_place(back, body),
                |_| {},
            );
        }
    }
}

pub(crate) struct Cards<'a> {
    pub design: &'a Design,
    pub icons: &'a IconSet,
    pub stack: Stack,
    pub upward: bool,
    pub bounds: Rect,
    /// Banners stay pointer transparent. History offers an explicit close button.
    pub dismiss_label: Option<&'a str>,
}

impl Cards<'_> {
    pub fn draw(&self, f: &mut Frame, n: &Notification, index: usize, remaining: usize) -> bool {
        let design = self.design;
        let hud = design.control_center_colors();
        let base = themes::hud(&hud);
        let muted = themes::hud_muted(base, &hud);
        let scale = design.typography;
        let original = f.theme();
        let rect = self.stack.row(self.bounds, index, self.upward);
        let kind = if self.dismiss_label.is_some() {
            "history"
        } else {
            "toast"
        };
        let id = format!("{kind}-{}", n.id);
        if remaining > 0 && index + 1 == self.stack.visible {
            self.stack
                .backs(f, design, rect, &id, remaining, self.upward);
        }
        let mut dismiss = false;
        let body = LayoutOpts {
            corner_radii: CornerRadii::uniform(19.0),
            ..materials::canvas_panel(design, &hud)
        };
        materials::place_floating(
            f,
            &id,
            SurfaceRole::Sheet,
            design,
            rect,
            f.opacity(),
            body,
            |f| {
                let text_w = (rect.w - 28.0 - 38.0 - 12.0 - 40.0).max(1.0);
                f.row()
                    .with_opts(&LayoutOpts {
                        width: rect.w,
                        height: rect.h,
                        gap: 12.0,
                        padding: Insets {
                            left: 14.0,
                            right: 14.0,
                            top: 0.0,
                            bottom: 0.0,
                        },
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        let app = n.app_id.as_deref().unwrap_or_default();
                        let key = app.strip_suffix(".desktop").unwrap_or(app);
                        let label = app_label(app);
                        if let Some(texture) = self
                            .icons
                            .get(key)
                            .or_else(|| self.icons.get(&key.to_lowercase()))
                        {
                            // SAFETY: AppCatalog retains the borrowed texture for this frame.
                            unsafe { f.image_rounded(texture.cast(), 38.0, 38.0, 11.0) };
                        } else {
                            f.set_theme(base.with_fg(hud.accent));
                            f.row()
                                .with_opts(&LayoutOpts {
                                    width: 38.0,
                                    height: 38.0,
                                    corner_radii: CornerRadii::uniform(12.0),
                                    bg: hud.selection_surface,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    f.centered(38.0, 38.0, |f| {
                                        if let Some(letter) = label.chars().next() {
                                            f.label_with(
                                                &letter.to_uppercase().to_string(),
                                                &LabelOpts {
                                                    size: 18.0,
                                                    weight: 600.0,
                                                    ..Default::default()
                                                },
                                            );
                                        } else {
                                            f.icon(Glyph::Bell.id(), 20.0);
                                        }
                                    });
                                });
                        }
                        f.column()
                            .with_opts(&LayoutOpts {
                                flex: 1.0,
                                gap: 1.0,
                                cross: Align::Start,
                                ..Default::default()
                            })
                            .show(|f| {
                                for (line, size, strong) in [
                                    (label.as_str(), scale.caption, false),
                                    (n.summary.as_str(), scale.body, true),
                                    (n.body.as_str(), scale.footnote, false),
                                ] {
                                    let Some(line) =
                                        line.lines().next().filter(|line| !line.is_empty())
                                    else {
                                        continue;
                                    };
                                    f.set_theme(if strong { base } else { muted });
                                    let text = ellipsize(f, line, size, text_w);
                                    f.label_with(
                                        &text,
                                        &LabelOpts {
                                            size,
                                            weight: if strong { 600.0 } else { 400.0 },
                                            ..Default::default()
                                        },
                                    );
                                }
                            });
                        if let Some(label) = self.dismiss_label {
                            f.set_theme(muted);
                            dismiss = f
                                .row()
                                .with_opts(&LayoutOpts {
                                    width: 28.0,
                                    height: 32.0,
                                    ..Default::default()
                                })
                                .id_label(&format!("{id}-dismiss"), label)
                                .show(|f| f.centered(28.0, 32.0, |f| f.icon(Glyph::X.id(), 15.0)))
                                .0
                                .clicked;
                        }
                    });
            },
        );
        f.set_theme(original);
        dismiss
    }
}

/// A readable app name from an application id: the last reverse-DNS segment
/// without a `.desktop` suffix (`org.gnome.Nautilus.desktop` → `Nautilus`).
pub(crate) fn app_label(app_id: &str) -> String {
    let trimmed = app_id.strip_suffix(".desktop").unwrap_or(app_id);
    trimmed
        .rsplit('.')
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}
