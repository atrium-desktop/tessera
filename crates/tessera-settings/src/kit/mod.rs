//! The Settings design kit: the one vocabulary every page is built from.
//!
//! Pages never pick colors, sizes, or paddings. They describe content — a
//! group of rows, a switch, a choice, a slider — and the kit lays it out from
//! the Settings design tokens in `tessera-design` ([`SettingsColors`],
//! [`SettingsMetrics`], and the product type scale), so every page reads as
//! part of the same application. The shape follows the Optics showcase
//! design system: an 8 px spacing scale, a single type ramp, a tonal plane
//! hierarchy, hairline-bordered cards whose rows are separated by inset
//! dividers, and a page column capped at a comfortable measure.
//!
//! # Text scale
//!
//! optics-ui grows every font with the accessibility text scale but leaves
//! explicit geometry alone. Everything here that holds text — control
//! heights, menu and field widths, gutters — goes through [`Kit::scaled`],
//! and a row whose control would crowd its title stacks the control beneath
//! the title instead.
//!
//! # Glyph budget
//!
//! optics-ui bakes every icon, at every device-pixel size, into its own mask
//! image, and one canvas pass can order only a small, fixed number of sampled
//! images (ADR-0295). The kit spends glyphs only where they identify
//! something — the search field, the page tile, the menu chevrons — and marks
//! tone and selection with shapes (dots, washes) instead.

mod controls;

pub(crate) use controls::{
    Name, button, choice, describe, field, segmented, segmented_width, slider, switch,
};
pub use tessera_design::PageTint;
pub(crate) use tessera_design::SettingsColors as Palette;

use optics_ui::IconId;
use optics_ui::{Align, Color, CornerRadii, Frame, Insets, LayoutOpts, Style, TextBuf};
use tessera_design::{Design, SettingsMetrics};
use tessera_i18n::{Localizer, Message};

/// The Settings metrics at 1× text scale.
pub(crate) const fn metrics() -> SettingsMetrics {
    SettingsMetrics::STANDARD
}

/// CSS weight tiers of the type ramp.
pub(crate) mod weight {
    pub const REGULAR: f32 = 400.0;
    pub const MEDIUM: f32 = 500.0;
    pub const SEMIBOLD: f32 = 600.0;
    pub const BOLD: f32 = 700.0;
}

/// Fixed vertical space inside a column. A uniform gap cannot say "this
/// heading belongs to the list under it".
pub(crate) fn spacer(f: &mut Frame, height: f32) {
    f.column()
        .with_opts(&LayoutOpts {
            height,
            ..Default::default()
        })
        .show(|_| {});
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ZoneEvent {
    Hover {
        binding: Option<usize>,
        place: Option<tessera_desktop::hot_zone::HotZonePlace>,
    },
    Select(usize),
    Move {
        index: usize,
        place: tessera_desktop::hot_zone::HotZonePlace,
        dragging: bool,
    },
    SelectEmpty(tessera_desktop::hot_zone::HotZonePlace),
}

pub(crate) enum PortraitChange {
    Photo(Option<String>),
    Automatic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WallpaperPickTarget {
    Source,
    Background,
    Layer(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WallpaperPreviewStatus {
    Loading,
    Ready,
    Failed,
}

pub(crate) enum Panel {
    Zones {
        display: (f32, f32),
        selected: Option<usize>,
        empty_place: Option<tessera_desktop::hot_zone::HotZonePlace>,
        policy: tessera_desktop::hot_zone::HotZonePolicy,
        preview_secondary: bool,
        replay: bool,
    },
    Dock {
        style: tessera_desktop::dock::MinimizeAnimationStyle,
        replay: bool,
    },
    Portrait(Option<PortraitChange>),
    Editor(Option<crate::editor::Command>),
    Wallpaper {
        draft: tessera_desktop::settings::WallpaperSettings,
        pick: Option<WallpaperPickTarget>,
    },
}

/// A single canvas region, resolved by node id after layout and scrolling.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Illustration {
    pub node: u64,
    pub family: tessera_design::device::Family,
    pub replay: bool,
}

/// Everything a page needs to draw itself: resolved colors, the design
/// tokens, the localizer, the width of the page column, and the text scale.
pub struct Kit<'a> {
    pub(crate) panel: std::cell::Cell<Option<(u64, Panel)>>,
    pub(crate) zone_event: Option<ZoneEvent>,
    pub(crate) portrait_status: Option<Message>,
    pub(crate) wallpaper_picked: Option<(WallpaperPickTarget, String)>,
    pub(crate) wallpaper_status: Option<WallpaperPreviewStatus>,
    pub(crate) editor: Option<&'a std::cell::RefCell<crate::editor::Editor>>,
    pub(crate) illustration: std::cell::Cell<Option<Illustration>>,
    pub(crate) palette: Palette,
    pub(crate) design: &'a Design,
    pub(crate) i18n: &'a Localizer,
    /// Outer width of the page column; cards span it.
    pub(crate) width: f32,
    /// The accessibility text scale optics-ui applies to every font.
    pub(crate) text_scale: f32,
}

/// Semantic tone of a callout or status mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Info,
    Warning,
    Critical,
}

/// Whether a control can act now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlState {
    Enabled,
    /// Present but blocked by another setting; shown dimmed.
    Disabled,
    /// The backend or device cannot serve it; shown as "Unavailable".
    Unavailable,
}

impl ControlState {
    pub(crate) fn enabled_if(enabled: bool) -> Self {
        if enabled {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }

    pub(crate) fn available_if(available: bool) -> Self {
        if available {
            Self::Enabled
        } else {
            Self::Unavailable
        }
    }
}

/// A tinted message spanning the page column.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Callout<'s> {
    pub id: &'s str,
    pub tone: Tone,
    pub title: &'s str,
    pub detail: Option<&'s str>,
    /// Label of an action button.
    pub action: Option<&'s str>,
    pub dismissible: bool,
}

impl<'s> Callout<'s> {
    pub(crate) fn new(id: &'s str, tone: Tone, title: &'s str) -> Self {
        Self {
            id,
            tone,
            title,
            detail: None,
            action: None,
            dismissible: false,
        }
    }

    pub(crate) fn detail(mut self, detail: &'s str) -> Self {
        self.detail = Some(detail);
        self
    }

    pub(crate) fn action(mut self, label: &'s str) -> Self {
        self.action = Some(label);
        self
    }

    pub(crate) fn dismissible(mut self) -> Self {
        self.dismissible = true;
        self
    }
}

/// One menu row.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChoiceSpec<'s> {
    pub id: &'s str,
    pub title: &'s str,
    pub subtitle: Option<&'s str>,
    pub items: &'s [&'s str],
    pub enabled: bool,
    /// Menu width at 1× text scale; long labels want more than the default.
    pub width: f32,
}

/// What the user did with a callout.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct CalloutResponse {
    pub action: bool,
    pub dismissed: bool,
}

/// One slider row.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SliderSpec<'s> {
    pub id: &'s str,
    pub title: &'s str,
    /// The formatted reading shown beside the title and read to assistive
    /// technology.
    pub value_text: &'s str,
    pub range: (f32, f32),
    /// Marks at the low and high ends of the track.
    pub ends: Option<(&'s str, &'s str)>,
    pub state: ControlState,
}

impl<'a> Kit<'a> {
    pub(crate) fn new(
        design: &'a Design,
        i18n: &'a Localizer,
        palette: Palette,
        width: f32,
        text_scale: f32,
    ) -> Self {
        Self {
            illustration: Default::default(),
            panel: Default::default(),
            zone_event: None,
            portrait_status: None,
            wallpaper_picked: None,
            wallpaper_status: None,
            editor: None,
            palette,
            design,
            i18n,
            width: width.max(1.0),
            text_scale: if text_scale.is_finite() && text_scale > 0.0 {
                text_scale
            } else {
                1.0
            },
        }
    }

    pub(crate) fn i18n(&self) -> &'a Localizer {
        self.i18n
    }

    pub(crate) fn palette(&self) -> &Palette {
        &self.palette
    }

    /// `px` of text-holding geometry at the current text scale. Geometry
    /// grows with larger text and never shrinks below its 1× size, so small
    /// text keeps comfortable targets.
    pub(crate) fn scaled(&self, px: f32) -> f32 {
        (px * self.text_scale.max(1.0)).round()
    }

    pub(crate) fn control_height(&self) -> f32 {
        self.scaled(metrics().control_height)
    }

    /// The rendered width of `text` at the logical `size`. optics-ui's
    /// measurement does not apply the text scale; rendering does.
    pub(crate) fn measure(&self, f: &Frame, text: &str, size: f32) -> f32 {
        f.measure_text(text, size * self.text_scale).width
    }

    pub(crate) fn tone_color(&self, tone: Tone) -> Color {
        match tone {
            Tone::Info => self.palette.accent_text,
            Tone::Warning => self.palette.warning,
            Tone::Critical => self.palette.critical,
        }
    }

    /// The type ramp, from the product type scale.
    pub(crate) fn title_size(&self) -> f32 {
        self.design.typography.hero
    }

    pub(crate) fn headline_size(&self) -> f32 {
        self.design.typography.headline
    }

    pub(crate) fn body_size(&self) -> f32 {
        self.design.typography.body
    }

    pub(crate) fn caption_size(&self) -> f32 {
        self.design.typography.label
    }

    pub(crate) fn eyebrow_size(&self) -> f32 {
        self.design.typography.footnote
    }

    /// One line of text.
    pub(crate) fn label(&self, f: &mut Frame, text: &str, size: f32, weight: f32, color: Color) {
        f.text(text).size(size).weight(weight).color(color).show();
    }

    /// Wrapped running text no wider than `max_width`.
    pub(crate) fn prose(&self, f: &mut Frame, text: &str, size: f32, color: Color, max_width: f32) {
        f.text(text)
            .size(size)
            .color(color)
            .wrap(true)
            .max_width(max_width.max(1.0))
            .show();
    }

    /// A glyph in `color`.
    pub(crate) fn glyph(&self, f: &mut Frame, icon: impl Into<IconId>, size: f32, color: Color) {
        let original = f.theme();
        f.set_theme(original.with_fg(color));
        f.icon(icon.into(), size);
        f.set_theme(original);
    }

    /// A rounded square of `fill` with a centered glyph: a page's identity
    /// tile and the empty-state mark.
    pub(crate) fn tile(
        &self,
        f: &mut Frame,
        icon: IconId,
        fill: Color,
        glyph_color: Color,
        size: f32,
        glyph: f32,
    ) {
        let inset = ((size - glyph) * 0.5).max(0.0);
        f.row()
            .with_opts(&LayoutOpts {
                width: size,
                height: size,
                padding: Insets::all(inset),
                corner_radii: CornerRadii::uniform((size * 0.28).round()),
                bg: fill,
                cross: Align::Center,
                ..Default::default()
            })
            .show(|f| self.glyph(f, icon, glyph, glyph_color));
    }

    /// Fixed vertical space.
    pub(crate) fn space(&self, f: &mut Frame, height: f32) {
        spacer(f, height);
    }

    /// The page header: identity tile, title, and one-line summary.
    pub(crate) fn page_header(
        &self,
        f: &mut Frame,
        icon: IconId,
        tint: PageTint,
        title: &str,
        summary: &str,
    ) {
        let m = metrics();
        let p = self.palette;
        f.row()
            .with_opts(&LayoutOpts {
                width: self.width,
                gap: m.space_lg,
                cross: Align::Center,
                padding: Insets::trbl(0.0, 0.0, 0.0, m.hang),
                ..Default::default()
            })
            .show(|f| {
                self.tile(f, icon, p.tint(tint), p.on_tint, m.page_tile, 24.0);
                f.column()
                    .with_opts(&LayoutOpts {
                        flex: 1.0,
                        gap: 2.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.text(title)
                            .size(self.title_size())
                            .weight(weight::BOLD)
                            .color(p.text)
                            .wrap(true)
                            .max_width((self.width - m.page_tile - m.space_lg - m.hang).max(1.0))
                            .show();
                        if !summary.is_empty() {
                            self.prose(
                                f,
                                summary,
                                self.body_size(),
                                p.text_secondary,
                                self.width - m.page_tile - m.space_lg - m.hang,
                            );
                        }
                    });
            });
    }

    /// A titled card of rows. `title` sits above the card, `footer` below it;
    /// both are optional. The closure adds rows through [`Group`]. Each group
    /// is its own id scope, so equal row titles in two groups never collide.
    pub(crate) fn group<R>(
        &self,
        f: &mut Frame,
        id: &str,
        title: Option<&str>,
        footer: Option<&str>,
        body: impl FnOnce(&mut Group<'_, '_, '_>) -> R,
    ) -> R {
        let m = metrics();
        let p = self.palette;
        f.push_id(id);
        let result = f
            .column()
            .with_opts(&LayoutOpts {
                width: self.width,
                gap: m.space_sm,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show_flat(|f| {
                if let Some(title) = title {
                    f.row()
                        .with_opts(&LayoutOpts {
                            padding: Insets::trbl(0.0, 0.0, 0.0, m.hang),
                            ..Default::default()
                        })
                        .show(|f| {
                            self.label(f, title, self.body_size(), weight::SEMIBOLD, p.text);
                        });
                }
                let result = f
                    .column()
                    .with_opts(&LayoutOpts {
                        bg: p.card,
                        border: p.card_border,
                        border_width: self.design.strokes.hairline,
                        corner_radii: CornerRadii::uniform(m.card_radius),
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show_flat(|f| {
                        // Controls rest one plane above the card. Without this
                        // scope a borderless button paints the page color and
                        // reads as a hole punched in the card.
                        f.push_style(
                            Style::new()
                                .with_bg(p.control)
                                .with_bg_hover(p.control_hover)
                                .with_bg_pressed(p.control_pressed),
                        );
                        let result = body(&mut Group {
                            f: &mut *f,
                            kit: self,
                            rows: 0,
                        });
                        f.pop_style();
                        result
                    });
                if let Some(footer) = footer {
                    self.footnote_with(f, footer, p.text_secondary);
                }
                result
            });
        f.pop_id();
        result
    }

    /// A tinted message spanning the page column, with an optional action
    /// button and an optional dismiss button.
    pub(crate) fn callout(&self, f: &mut Frame, callout: &Callout<'_>) -> CalloutResponse {
        let m = metrics();
        let p = self.palette;
        let color = self.tone_color(callout.tone);
        let dismiss = self.i18n.text(Message::SettingsDismiss);
        let button_w =
            |label: &str| self.measure(f, label, self.body_size()) + 2.0 * m.space_md + m.space_md;
        let trailing = callout.action.map_or(0.0, button_w)
            + if callout.dismissible {
                button_w(dismiss)
            } else {
                0.0
            };
        let text_w = self.width - 2.0 * m.space_lg - 8.0 - m.space_md - trailing;
        let mut response = CalloutResponse::default();
        f.push_id(callout.id);
        f.row()
            .with_opts(&LayoutOpts {
                width: self.width,
                min_height: self.scaled(48.0),
                padding: Insets::xy(m.space_lg, m.space_md),
                gap: m.space_md,
                cross: Align::Center,
                bg: p.wash(color, false),
                border: p.wash(color, true),
                border_width: self.design.strokes.hairline,
                corner_radii: CornerRadii::uniform(m.card_radius),
                ..Default::default()
            })
            .show(|f| {
                self.dot(f, color);
                f.column()
                    .with_opts(&LayoutOpts {
                        flex: 1.0,
                        gap: 2.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.text(callout.title)
                            .size(self.body_size())
                            .weight(weight::MEDIUM)
                            .color(p.text)
                            .wrap(true)
                            .max_width(text_w.max(1.0))
                            .show();
                        if let Some(detail) = callout.detail.filter(|detail| !detail.is_empty()) {
                            self.prose(f, detail, self.caption_size(), p.text_secondary, text_w);
                        }
                    });
                f.push_style(
                    Style::new()
                        .with_bg(p.control)
                        .with_bg_hover(p.control_hover)
                        .with_bg_pressed(p.control_pressed),
                );
                if let Some(action) = callout.action {
                    response.action = button(f, self, action, false, false);
                }
                if callout.dismissible {
                    response.dismissed = button(f, self, dismiss, false, false);
                }
                f.pop_style();
            });
        f.pop_id();
        response
    }

    /// A centered, quiet placeholder for a page with nothing to edit.
    pub(crate) fn empty_state(&self, f: &mut Frame, icon: IconId, title: &str, detail: &str) {
        let m = metrics();
        let p = self.palette;
        let text_w = (self.width - 2.0 * m.space_xxl).min(self.scaled(420.0));
        f.column()
            .with_opts(&LayoutOpts {
                width: self.width,
                padding: Insets::xy(m.space_xxl, 40.0),
                gap: m.space_sm,
                cross: Align::Center,
                bg: p.card,
                border: p.card_border,
                border_width: self.design.strokes.hairline,
                corner_radii: CornerRadii::uniform(m.card_radius),
                ..Default::default()
            })
            .show(|f| {
                self.tile(f, icon, p.control, p.text_secondary, 48.0, 24.0);
                self.space(f, m.space_xs);
                f.text(title)
                    .size(self.headline_size())
                    .weight(weight::SEMIBOLD)
                    .color(p.text)
                    .wrap(true)
                    .max_width(text_w.max(1.0))
                    .align(Align::Center)
                    .show();
                if !detail.is_empty() {
                    f.text(detail)
                        .size(self.body_size())
                        .color(p.text_secondary)
                        .wrap(true)
                        .max_width(text_w.max(1.0))
                        .align(Align::Center)
                        .show();
                }
            });
    }

    /// A small secondary paragraph between groups (apply semantics, hints).
    pub(crate) fn footnote(&self, f: &mut Frame, text: &str) {
        self.footnote_with(f, text, self.palette.text_tertiary);
    }

    fn footnote_with(&self, f: &mut Frame, text: &str, color: Color) {
        let m = metrics();
        f.row()
            .with_opts(&LayoutOpts {
                padding: Insets::trbl(0.0, m.hang, 0.0, m.hang),
                ..Default::default()
            })
            .show(|f| {
                self.prose(
                    f,
                    text,
                    self.caption_size(),
                    color,
                    self.width - m.hang * 2.0,
                );
            });
    }

    /// A small colored status dot.
    pub(crate) fn dot(&self, f: &mut Frame, color: Color) {
        f.row()
            .with_opts(&LayoutOpts {
                width: 8.0,
                height: 8.0,
                bg: color,
                corner_radii: CornerRadii::uniform(4.0),
                ..Default::default()
            })
            .show(|_| {});
    }
}

/// The rows of one settings card. Each row is separated from the previous one
/// by a hairline inset to the row's text gutter.
pub(crate) struct Group<'g, 'fr, 'k> {
    f: &'g mut Frame<'fr>,
    kit: &'g Kit<'k>,
    rows: usize,
}

impl<'k> Group<'_, '_, 'k> {
    pub(crate) fn kit(&self) -> &Kit<'k> {
        self.kit
    }

    /// Inner width of a row (card width minus the row's side padding).
    pub(crate) fn inner_width(&self) -> f32 {
        (self.kit.width - 2.0 * metrics().row_pad_x).max(1.0)
    }

    /// Whether `trailing` px of controls would crowd a row's title, so the
    /// row stacks the controls beneath it.
    fn stacks(&self, trailing: f32) -> bool {
        trailing > self.inner_width() * 0.55
    }

    fn divider(&mut self) {
        let m = metrics();
        if self.rows > 0 {
            let color = self.kit.palette.divider;
            let hairline = self.kit.design.strokes.hairline;
            self.f
                .row()
                .with_opts(&LayoutOpts {
                    height: hairline,
                    padding: Insets::trbl(0.0, 0.0, 0.0, m.row_pad_x),
                    ..Default::default()
                })
                .show(|f| {
                    f.row()
                        .with_opts(&LayoutOpts {
                            flex: 1.0,
                            height: hairline,
                            bg: color,
                            ..Default::default()
                        })
                        .show(|_| {});
                });
        }
        self.rows += 1;
    }

    /// A free-form row spanning the card's inner width. Each row is its own
    /// id scope.
    pub(crate) fn custom<R>(&mut self, body: impl FnOnce(&mut Frame, &Kit<'k>) -> R) -> R {
        let m = metrics();
        self.divider();
        let kit = self.kit;
        self.f.push_id_int(self.rows as i64);
        let result = self
            .f
            .column()
            .with_opts(&LayoutOpts {
                min_height: m.row_min_height,
                padding: Insets::xy(m.row_pad_x, m.row_pad_y),
                gap: m.space_sm,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show_flat(|f| body(f, kit));
        self.f.pop_id();
        result
    }

    /// A title (and optional subtitle) with `trailing_w` px of controls at
    /// the end of the row, built by `trailing`. When the controls would
    /// crowd the title (large text, narrow window) they move beneath it.
    pub(crate) fn row<R>(
        &mut self,
        title: &str,
        subtitle: Option<&str>,
        enabled: bool,
        trailing_w: f32,
        trailing: impl FnOnce(&mut Frame, &Kit<'k>) -> R,
    ) -> R {
        let m = metrics();
        self.divider();
        let kit = self.kit;
        let p = kit.palette;
        let stacked = self.stacks(trailing_w);
        let text_w = if stacked || trailing_w <= 0.0 {
            self.inner_width()
        } else {
            (self.inner_width() - trailing_w - m.row_gap).max(80.0)
        };
        let text = |f: &mut Frame| {
            f.column()
                .with_opts(&LayoutOpts {
                    flex: 1.0,
                    gap: 2.0,
                    ..Default::default()
                })
                .show(|f| {
                    kit.prose(
                        f,
                        title,
                        kit.body_size(),
                        if enabled { p.text } else { p.text_tertiary },
                        text_w,
                    );
                    if let Some(subtitle) = subtitle.filter(|subtitle| !subtitle.is_empty()) {
                        kit.prose(
                            f,
                            subtitle,
                            kit.caption_size(),
                            if enabled {
                                p.text_secondary
                            } else {
                                p.text_tertiary
                            },
                            text_w,
                        );
                    }
                });
        };
        self.f.push_id_int(self.rows as i64);
        let opts = LayoutOpts {
            min_height: m.row_min_height,
            padding: Insets::xy(m.row_pad_x, m.row_pad_y),
            gap: if stacked { m.space_sm } else { m.row_gap },
            cross: if stacked { Align::Start } else { Align::Center },
            ..Default::default()
        };
        let result = if stacked {
            self.f.column().with_opts(&opts).show_flat(|f| {
                text(f);
                trailing(f, kit)
            })
        } else {
            self.f.row().with_opts(&opts).show_flat(|f| {
                text(f);
                trailing(f, kit)
            })
        };
        self.f.pop_id();
        result
    }

    /// A row ending in a switch. Returns whether the value changed.
    pub(crate) fn switch(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        value: &mut bool,
        enabled: bool,
    ) -> bool {
        let width = self.kit.scaled(40.0);
        self.row(title, subtitle, enabled, width, |f, kit| {
            let name = Name {
                title,
                description: subtitle,
            };
            switch(f, kit, id, name, value, !enabled)
        })
    }

    /// The width of a trailing menu, at the current text scale.
    pub(crate) fn choice_width(&self, base: f32) -> f32 {
        self.kit.scaled(base).min(self.inner_width())
    }

    /// A row ending in a pop-up menu of `items`, at the standard menu width.
    /// Returns whether the selection changed.
    pub(crate) fn choice(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        selected: &mut usize,
        items: &[&str],
        enabled: bool,
    ) -> bool {
        let spec = ChoiceSpec {
            id,
            title,
            subtitle,
            items,
            enabled,
            width: metrics().choice_width,
        };
        self.choice_with(&spec, selected)
    }

    /// A row ending in a pop-up menu described by `spec`.
    pub(crate) fn choice_with(&mut self, spec: &ChoiceSpec<'_>, selected: &mut usize) -> bool {
        let width = self.choice_width(spec.width);
        self.row(spec.title, spec.subtitle, spec.enabled, width, |f, kit| {
            choice(f, kit, spec.id, selected, spec.items, width, !spec.enabled)
        })
    }

    /// A row ending in a segmented control of `items` (short, mutually
    /// exclusive labels). A segmented control cannot wrap or truncate
    /// gracefully, so when its labels do not fit the row whole (large text, a
    /// narrow window, a long translation) the row offers the same choice as a
    /// menu instead.
    pub(crate) fn segmented(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        selected: &mut usize,
        items: &[&str],
    ) -> bool {
        let width = segmented_width(self.f, self.kit, items);
        if width > self.inner_width() {
            return self.choice(id, title, subtitle, selected, items, true);
        }
        self.row(title, subtitle, true, width, |f, kit| {
            segmented(f, kit, id, selected, items, width)
        })
    }

    /// A row ending in a single-line text field.
    pub(crate) fn field(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        buffer: &mut TextBuf,
        placeholder: Option<&str>,
    ) -> bool {
        let width = self
            .kit
            .scaled(metrics().field_width)
            .min(self.inner_width());
        self.row(title, subtitle, true, width, |f, kit| {
            let name = Name {
                title,
                description: subtitle,
            };
            field(f, kit, id, name, buffer, placeholder, width)
        })
    }

    /// Reserve a focusable canvas in the scrolled card. The renderer uses the
    /// resolved bounds, including the scroll offset, for painting and picking.
    pub(crate) fn canvas(&mut self, label: Message, height: f32) -> (u64, bool) {
        let width = self.inner_width();
        self.custom(|f, k| {
            f.push_style(
                Style::new()
                    .with_bg_hover(Color::TRANSPARENT)
                    .with_bg_pressed(Color::TRANSPARENT),
            );
            let r = f
                .column()
                .with_opts(&LayoutOpts {
                    width,
                    height,
                    ..Default::default()
                })
                .id_label("preview", k.i18n.text(label))
                .empty();
            f.pop_style();
            (r.id, r.clicked)
        })
    }

    /// Keep the illustration in the same group and id scope as its caption.
    pub(crate) fn device_header(
        &mut self,
        family: tessera_design::device::Family,
        title: &str,
        vendor: &str,
    ) {
        let width = self.inner_width();
        self.custom(|f, k| {
            f.column()
                .with_opts(&LayoutOpts {
                    width,
                    cross: Align::Center,
                    gap: metrics().space_sm,
                    ..Default::default()
                })
                .show(|f| {
                    // Keep the keyboard focus ring, but let the card show
                    // through the entire pointer target, even when pressed.
                    f.push_style(
                        Style::new()
                            .with_bg_hover(Color::TRANSPARENT)
                            .with_bg_pressed(Color::TRANSPARENT),
                    );
                    let r = f
                        .column()
                        .with_opts(&LayoutOpts {
                            width,
                            height: (width * 0.68).min(250.),
                            ..Default::default()
                        })
                        .id_label("device-art", k.i18n.text(Message::ReplayDevice))
                        .empty();
                    f.pop_style();
                    k.illustration.set(Some(Illustration {
                        node: r.id,
                        family,
                        replay: r.clicked,
                    }));
                    f.text(title)
                        .size(k.headline_size())
                        .weight(weight::SEMIBOLD)
                        .color(k.palette.text)
                        .wrap(true)
                        .max_width(width)
                        .show();
                    if !vendor.is_empty() {
                        k.prose(f, vendor, k.body_size(), k.palette.text_secondary, width);
                    }
                });
        });
    }

    /// A read-only value at the end of a row.
    pub(crate) fn value(&mut self, title: &str, subtitle: Option<&str>, value: &str) {
        let kit = self.kit;
        let width = kit.measure(self.f, value, kit.body_size()).ceil();
        let p = kit.palette;
        let available = self.inner_width();
        self.row(title, subtitle, true, width, |f, kit| {
            kit.prose(f, value, kit.body_size(), p.text_secondary, available);
        });
    }

    /// A slider row: title and formatted reading on the first line, the track
    /// between two end marks below. An unavailable slider reads
    /// "Unavailable" instead of offering a dead control; a disabled one stays
    /// in place, dimmed.
    pub(crate) fn slider(&mut self, spec: &SliderSpec<'_>, value: &mut f32) -> bool {
        if spec.state == ControlState::Unavailable {
            let unavailable = self.kit.i18n.text(Message::Unavailable);
            self.value(spec.title, None, unavailable);
            return false;
        }
        let m = metrics();
        let inner = self.inner_width();
        let disabled = spec.state == ControlState::Disabled;
        let kit = self.kit;
        let end_w = spec.ends.map_or(0.0, |(low, high)| {
            let size = kit.eyebrow_size();
            kit.scaled(m.slider_end_min)
                .max(kit.measure(self.f, low, size).ceil())
                .max(kit.measure(self.f, high, size).ceil())
        });
        self.custom(|f, kit| {
            let p = kit.palette;
            let (title_color, mark_color) = if disabled {
                (p.text_tertiary, p.text_tertiary)
            } else {
                (p.text, p.text_secondary)
            };
            f.row()
                .with_opts(&LayoutOpts {
                    gap: m.space_md,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    f.text(spec.title)
                        .size(kit.body_size())
                        .color(title_color)
                        .flex(1.0)
                        .show();
                    kit.label(
                        f,
                        spec.value_text,
                        kit.body_size(),
                        weight::MEDIUM,
                        mark_color,
                    );
                });
            let mut changed = false;
            f.row()
                .with_opts(&LayoutOpts {
                    width: inner,
                    gap: m.space_md,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    // End marks sit in equal gutters so every track in a
                    // card starts and ends on the same vertical.
                    if let Some((low, _)) = spec.ends {
                        f.text(low)
                            .size(kit.eyebrow_size())
                            .color(p.text_tertiary)
                            .width(end_w)
                            .show();
                    }
                    let name = Name {
                        title: spec.title,
                        description: None,
                    };
                    changed = slider(
                        f,
                        spec.id,
                        name,
                        spec.value_text,
                        value,
                        spec.range,
                        disabled,
                    );
                    if let Some((_, high)) = spec.ends {
                        f.text(high)
                            .size(kit.eyebrow_size())
                            .color(p.text_tertiary)
                            .width(end_w)
                            .align(Align::End)
                            .show();
                    }
                });
            changed
        })
    }

    /// A short note inside the card, colored by `tone` (or secondary text
    /// when `None`).
    pub(crate) fn note(&mut self, tone: Option<Tone>, text: &str) {
        let width = self.inner_width();
        self.custom(|f, kit| {
            let p = kit.palette;
            f.row()
                .with_opts(&LayoutOpts {
                    gap: metrics().space_sm,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    let color = match tone {
                        Some(tone) => {
                            let color = kit.tone_color(tone);
                            kit.dot(f, color);
                            color
                        }
                        None => p.text_secondary,
                    };
                    kit.prose(f, text, kit.caption_size(), color, width - 16.0);
                });
        });
    }
}
