//! Declarative Inspector drawer rendered with native `optics-ui` high-level
//! widgets (`switch`, `segmented`, `slider_with`, `action`, `scroll_area`)
//! themed through Tessera's [`SettingsColors`].
//!
//! Seamlessly attaches to the right or bottom edge of the preview window
//! (`F12` to hide or expand), automatically switching between a spacious
//! `320px` right sidebar and a responsive 2-column bottom tray on wide-short
//! components or narrow portrait tiles (ADR-0278, ADR-0349).

use optics_ui::patterns::SegmentedControl;
use optics_ui::{
    Align, ButtonVariant, Color, CornerRadii, CursorHint, Frame, Icon, Input, Insets, LayoutOpts,
    SliderOpts, Style, Ui,
};
use tessera_design::{Design, SettingsColors};
use tessera_shell::scene::Scene;

/// Default logical width of the attached Inspector drawer when docked on the right.
pub const INSPECTOR_DRAWER_WIDTH: u32 = 320;
/// Default logical height of the attached Inspector drawer when docked on the bottom.
pub const INSPECTOR_BOTTOM_HEIGHT: u32 = 280;

/// Which edge of the Inspector drawer touches the pure preview stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamEdge {
    /// Drawer is docked on the right side of the stage (1px hairline on left).
    Left,
    /// Drawer is docked below the stage (1px hairline on top).
    Top,
}

/// One declarative control rendered inside the attached Inspector drawer.
#[derive(Debug, Clone)]
pub enum Control {
    /// Section heading starting a new hairline-bordered card group.
    Section(&'static str),
    /// One-shot trigger action row (e.g. "Post Sample Notification").
    Action {
        id: &'static str,
        label: &'static str,
        accent: bool,
    },
    /// On/off native switch row reflecting live component or host state.
    Toggle {
        id: &'static str,
        label: &'static str,
        active: bool,
    },
    /// Mutually exclusive native segmented choice row.
    Choice {
        id: &'static str,
        label: &'static str,
        options: &'static [(&'static str, &'static str)],
        selected: &'static str,
    },
    /// Stepped numeric control (renders a smooth native `slider` for wide ranges
    /// like `0..=100%`, or a compact `[ − | + ]` stepper for small discrete counts).
    Stepper {
        id: &'static str,
        label: &'static str,
        value: i32,
        min: i32,
        max: i32,
        step: i32,
        unit: &'static str,
    },
}

/// Interaction event emitted when the user activates a control in the Inspector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlEvent {
    Action(&'static str),
    Toggle(&'static str, bool),
    Choice(&'static str, &'static str),
    Stepper(&'static str, i32),
}

/// Built-in universal control IDs handled directly by the preview host.
pub(crate) const ID_REOPEN: &str = "__reopen";
pub(crate) const ID_HIDE_DRAWER: &str = "__hide_drawer";
pub(crate) const ID_THEME: &str = "__theme";
pub(crate) const ID_HIGH_CONTRAST: &str = "__high_contrast";
pub(crate) const ID_REDUCED_MOTION: &str = "__reduced_motion";
pub(crate) const ID_EXPORT_PNG: &str = "__export_png";

const HEADER_H: f32 = 42.0;
const FOOTER_H: f32 = 28.0;
const OUTER_PAD: f32 = 12.0;
const CARD_RADIUS: f32 = 12.0;
const CONTROL_RADIUS: f32 = 8.0;
const CONTROL_H: f32 = 28.0;
const ROW_PAD_X: f32 = 12.0;
const ROW_PAD_Y: f32 = 8.0;
const ROW_MIN_H: f32 = 38.0;
const TWO_COL_BREAKPOINT: f32 = 540.0;

const WEIGHT_MEDIUM: f32 = 500.0;
const WEIGHT_SEMIBOLD: f32 = 600.0;

/// Stateful Optics-UI renderer for the attached Inspector drawer.
pub struct InspectorUi {
    ui: Ui,
    scene: Option<Scene>,
    status_line: Option<String>,
    last_design: Option<Design>,
}

impl InspectorUi {
    /// Create a headless Inspector UI (for offline unit tests).
    pub fn new(scale: f32) -> Result<Self, String> {
        let ui = Ui::headless().map_err(|e| format!("inspector ui init: {e}"))?;
        Ok(Self::from_ui(ui, scale))
    }

    /// Create a GPU-backed Inspector UI bound to the host's live `optics_gfx_device`.
    ///
    /// # Safety
    /// `device` must be a live, non-null `optics_gfx_device` pointer that outlives
    /// the returned `InspectorUi`.
    pub unsafe fn with_device(device: *mut std::ffi::c_void, scale: f32) -> Result<Self, String> {
        // SAFETY: caller upholds live GPU device lifetime contract.
        let ui = unsafe { Ui::with_device(device.cast::<optics_ui::sys::optics_gfx_device>()) }
            .map_err(|e| format!("inspector gpu ui init: {e}"))?;
        Ok(Self::from_ui(ui, scale))
    }

    fn from_ui(mut ui: Ui, scale: f32) -> Self {
        let _ = tessera_design::icons::install(&mut ui);
        ui.set_scale(scale.max(1.0));
        Self {
            ui,
            scene: None,
            status_line: None,
            last_design: None,
        }
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.ui.set_scale(scale.max(1.0));
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.ui.set_reduced_motion(reduced);
    }

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.status_line = Some(message.into());
    }

    pub fn anim_pending(&self) -> bool {
        self.ui.anim_pending()
    }

    pub fn cursor_hint(&self) -> CursorHint {
        self.ui.cursor_hint()
    }

    /// Build one Inspector frame and return any triggered [`ControlEvent`].
    pub fn prepare(
        &mut self,
        input: &Input,
        design: &Design,
        surface_visible: bool,
        seam: SeamEdge,
        controls: &[Control],
    ) -> Result<Option<ControlEvent>, String> {
        let palette = SettingsColors::for_design(design);
        if self.last_design.as_ref() != Some(design) {
            self.ui.set_theme(palette.theme(design));
            self.last_design = Some(*design);
        }

        let size = input.display_size();
        let status_line = self.status_line.as_deref();
        let mut triggered = None;

        self.ui.frame(input, |frame| {
            triggered = render_drawer(
                frame,
                design,
                &palette,
                size,
                surface_visible,
                seam,
                controls,
                status_line,
            );
        });

        let scene = Scene::capture(&mut self.ui).map_err(|e| format!("inspector scene: {e}"))?;
        scene
            .activate(&mut self.ui)
            .map_err(|e| format!("inspector activate: {e}"))?;
        self.scene = Some(scene);
        Ok(triggered)
    }

    /// Submit the prepared Inspector scene onto an active canvas pass at physical
    /// pixel position `origin_px` (e.g. `(stage_pw as f32, 0.0)`).
    ///
    /// # Safety
    /// `canvas` must be a live, open `optics_gfx_canvas` pass pointer created on
    /// the same graphics device as this `InspectorUi`.
    pub unsafe fn submit_at(
        &self,
        canvas: *mut std::ffi::c_void,
        origin_px: (f32, f32),
    ) -> Result<(), String> {
        let Some(scene) = &self.scene else {
            return Ok(());
        };
        // `Scene::draw` translates by `(-offset.0, -offset.1)`, so negating
        // `origin_px` places the drawer cleanly at `(+origin_px.0, +origin_px.1)`.
        // SAFETY: caller upholds live open canvas pass contract.
        unsafe { scene.draw(canvas, (-origin_px.0, -origin_px.1)) }
            .map_err(|e| format!("inspector draw: {e}"))
    }
}

struct ControlGroup<'a> {
    heading: Option<&'static str>,
    items: Vec<&'a Control>,
}

fn group_controls(controls: &[Control]) -> Vec<ControlGroup<'_>> {
    let mut groups: Vec<ControlGroup<'_>> = Vec::new();
    for control in controls {
        match control {
            Control::Section(heading) => {
                groups.push(ControlGroup {
                    heading: Some(heading),
                    items: Vec::new(),
                });
            }
            item => {
                if groups.is_empty() {
                    groups.push(ControlGroup {
                        heading: None,
                        items: Vec::new(),
                    });
                }
                if let Some(last) = groups.last_mut() {
                    last.items.push(item);
                }
            }
        }
    }
    groups.retain(|g| !g.items.is_empty());
    groups
}

type GroupColumn<'a> = Vec<(usize, &'a ControlGroup<'a>)>;

/// Partition groups into two balanced columns (by item weight) for wide bottom drawers.
fn split_two_columns<'a>(groups: &'a [ControlGroup<'a>]) -> (GroupColumn<'a>, GroupColumn<'a>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut left_weight = 0usize;
    let mut right_weight = 0usize;
    for (idx, group) in groups.iter().enumerate() {
        let weight = group.items.len() + 1;
        if left_weight <= right_weight {
            left.push((idx, group));
            left_weight += weight;
        } else {
            right.push((idx, group));
            right_weight += weight;
        }
    }
    (left, right)
}

#[allow(clippy::too_many_arguments)]
fn render_drawer(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    size: (f32, f32),
    surface_visible: bool,
    seam: SeamEdge,
    controls: &[Control],
    status_line: Option<&str>,
) -> Option<ControlEvent> {
    f.set_theme(p.theme(design));
    let hairline = design.strokes.hairline;
    let total_w = size.0.max(1.0);
    let total_h = size.1.max(1.0);
    let mut triggered: Option<ControlEvent> = None;

    match seam {
        SeamEdge::Left => {
            let content_w = (total_w - hairline).max(1.0);
            f.row()
                .with_opts(&LayoutOpts {
                    width: total_w,
                    height: total_h,
                    bg: p.rail,
                    ..Default::default()
                })
                .show(|f| {
                    f.column()
                        .with_opts(&LayoutOpts {
                            width: hairline,
                            height: total_h,
                            bg: p.divider,
                            ..Default::default()
                        })
                        .show(|_| {});
                    render_drawer_column(
                        f,
                        design,
                        p,
                        content_w,
                        total_h,
                        surface_visible,
                        controls,
                        status_line,
                        &mut triggered,
                    );
                });
        }
        SeamEdge::Top => {
            let content_h = (total_h - hairline).max(1.0);
            f.column()
                .with_opts(&LayoutOpts {
                    width: total_w,
                    height: total_h,
                    bg: p.rail,
                    cross: Align::Stretch,
                    ..Default::default()
                })
                .show(|f| {
                    render_h_rule(f, total_w, hairline, p.divider);
                    render_drawer_column(
                        f,
                        design,
                        p,
                        total_w,
                        content_h,
                        surface_visible,
                        controls,
                        status_line,
                        &mut triggered,
                    );
                });
        }
    }

    triggered
}

#[allow(clippy::too_many_arguments)]
fn render_drawer_column(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    content_w: f32,
    content_h: f32,
    surface_visible: bool,
    controls: &[Control],
    status_line: Option<&str>,
    triggered: &mut Option<ControlEvent>,
) {
    let hairline = design.strokes.hairline;
    let avail_w = (content_w - OUTER_PAD * 2.0 - 6.0).max(160.0);
    let two_cols = avail_w >= TWO_COL_BREAKPOINT;

    f.column()
        .with_opts(&LayoutOpts {
            width: content_w,
            height: content_h,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show(|f| {
            render_header(f, design, p, content_w, surface_visible, triggered);
            render_h_rule(f, content_w, hairline, p.divider);

            if !surface_visible {
                render_reopen_callout(f, design, p, content_w, triggered);
            }

            let groups = group_controls(controls);
            f.scroll_area("inspector-controls-scroll")
                .flex(1.0)
                .padding_insets(Insets::trbl(
                    OUTER_PAD,
                    OUTER_PAD,
                    OUTER_PAD + 4.0,
                    OUTER_PAD,
                ))
                .show(|f| {
                    if two_cols && groups.len() > 1 {
                        let col_gap = 12.0;
                        let col_w = ((avail_w - col_gap) * 0.5).floor().max(220.0);
                        let (left, right) = split_two_columns(&groups);
                        f.row()
                            .with_opts(&LayoutOpts {
                                width: col_w * 2.0 + col_gap,
                                gap: col_gap,
                                cross: Align::Start,
                                ..Default::default()
                            })
                            .show(|f| {
                                f.column()
                                    .with_opts(&LayoutOpts {
                                        width: col_w,
                                        gap: 12.0,
                                        cross: Align::Stretch,
                                        ..Default::default()
                                    })
                                    .show(|f| {
                                        for (g_idx, group) in left {
                                            render_group(
                                                f, design, p, g_idx, group, col_w, triggered,
                                            );
                                        }
                                    });
                                f.column()
                                    .with_opts(&LayoutOpts {
                                        width: col_w,
                                        gap: 12.0,
                                        cross: Align::Stretch,
                                        ..Default::default()
                                    })
                                    .show(|f| {
                                        for (g_idx, group) in right {
                                            render_group(
                                                f, design, p, g_idx, group, col_w, triggered,
                                            );
                                        }
                                    });
                            });
                    } else {
                        f.column()
                            .with_opts(&LayoutOpts {
                                width: avail_w,
                                gap: 14.0,
                                cross: Align::Stretch,
                                ..Default::default()
                            })
                            .show(|f| {
                                for (g_idx, group) in groups.iter().enumerate() {
                                    render_group(f, design, p, g_idx, group, avail_w, triggered);
                                }
                            });
                    }
                });

            render_h_rule(f, content_w, hairline, p.divider);
            render_footer(f, design, p, content_w, status_line);
        });
}

fn render_h_rule(f: &mut Frame, width: f32, height: f32, color: Color) {
    f.row()
        .with_opts(&LayoutOpts {
            width,
            height,
            bg: color,
            ..Default::default()
        })
        .show(|_| {});
}

fn render_header(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    width: f32,
    surface_visible: bool,
    triggered: &mut Option<ControlEvent>,
) {
    let dot_color = if surface_visible {
        p.success
    } else {
        p.text_tertiary
    };
    let state_label = if surface_visible { "Live" } else { "Hidden" };

    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: HEADER_H,
            padding: Insets::xy(OUTER_PAD, 0.0),
            gap: 8.0,
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.row()
                .with_opts(&LayoutOpts {
                    width: 7.0,
                    height: 7.0,
                    bg: dot_color,
                    corner_radii: CornerRadii::uniform(3.5),
                    ..Default::default()
                })
                .show(|_| {});

            f.text("Inspector")
                .size(design.typography.body)
                .weight(WEIGHT_SEMIBOLD)
                .color(p.text)
                .show();

            f.text(state_label)
                .size(design.typography.label)
                .color(p.text_secondary)
                .show();

            f.flex(1.0);
            f.spacer(0.0);

            f.push_style(
                Style::new()
                    .with_bg(p.control)
                    .with_bg_hover(p.control_hover)
                    .with_bg_pressed(p.control_pressed)
                    .with_fg(p.text_secondary),
            );
            if f.action("Hide")
                .variant(ButtonVariant::Default)
                .height(24.0)
                .show()
                .clicked
                && triggered.is_none()
            {
                *triggered = Some(ControlEvent::Action(ID_HIDE_DRAWER));
            }
            f.pop_style();
        });
}

fn render_reopen_callout(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    width: f32,
    triggered: &mut Option<ControlEvent>,
) {
    f.row()
        .with_opts(&LayoutOpts {
            width,
            padding: Insets::trbl(OUTER_PAD, OUTER_PAD, 0.0, OUTER_PAD),
            ..Default::default()
        })
        .show(|f| {
            f.row()
                .with_opts(&LayoutOpts {
                    flex: 1.0,
                    min_height: 40.0,
                    padding: Insets::xy(10.0, 6.0),
                    gap: 8.0,
                    cross: Align::Center,
                    bg: p.wash(p.accent, false),
                    border: p.wash(p.accent, true),
                    border_width: design.strokes.hairline,
                    corner_radii: CornerRadii::uniform(10.0),
                    ..Default::default()
                })
                .show(|f| {
                    f.text("Surface retracted")
                        .size(design.typography.label)
                        .weight(WEIGHT_MEDIUM)
                        .color(p.text)
                        .flex(1.0)
                        .ellipsis()
                        .show();

                    if f.action("Reopen").primary().height(26.0).show().clicked
                        && triggered.is_none()
                    {
                        *triggered = Some(ControlEvent::Action(ID_REOPEN));
                    }
                });
        });
}

fn render_footer(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    width: f32,
    status_line: Option<&str>,
) {
    let (text, color) = match status_line {
        Some(msg) => (msg, p.accent_text),
        None => ("F12 drawer · Space / click stage reopen", p.text_tertiary),
    };
    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: FOOTER_H,
            padding: Insets::xy(OUTER_PAD, 0.0),
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.text(text)
                .size(design.typography.footnote)
                .color(color)
                .ellipsis()
                .show();
        });
}

fn render_group(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    group_idx: usize,
    group: &ControlGroup<'_>,
    card_w: f32,
    triggered: &mut Option<ControlEvent>,
) {
    let hairline = design.strokes.hairline;
    f.push_id_int(group_idx as i64);
    f.column()
        .with_opts(&LayoutOpts {
            width: card_w,
            gap: 6.0,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show_flat(|f| {
            if let Some(heading) = group.heading {
                f.row()
                    .with_opts(&LayoutOpts {
                        padding: Insets::trbl(0.0, 0.0, 0.0, 4.0),
                        ..Default::default()
                    })
                    .show(|f| {
                        f.text(heading)
                            .size(design.typography.label)
                            .weight(WEIGHT_SEMIBOLD)
                            .color(p.text_secondary)
                            .show();
                    });
            }

            f.column()
                .with_opts(&LayoutOpts {
                    width: card_w,
                    bg: p.card,
                    border: p.card_border,
                    border_width: hairline,
                    corner_radii: CornerRadii::uniform(CARD_RADIUS),
                    cross: Align::Stretch,
                    ..Default::default()
                })
                .show_flat(|f| {
                    f.push_style(
                        Style::new()
                            .with_bg(p.control)
                            .with_bg_hover(p.control_hover)
                            .with_bg_pressed(p.control_pressed),
                    );
                    let row_w = (card_w - hairline * 2.0).max(120.0);
                    let inner_w = (row_w - ROW_PAD_X * 2.0).max(80.0);

                    for (item_idx, control) in group.items.iter().enumerate() {
                        if item_idx > 0 {
                            f.row()
                                .with_opts(&LayoutOpts {
                                    height: hairline,
                                    padding: Insets::trbl(0.0, 0.0, 0.0, ROW_PAD_X),
                                    ..Default::default()
                                })
                                .show(|f| {
                                    f.row()
                                        .with_opts(&LayoutOpts {
                                            flex: 1.0,
                                            height: hairline,
                                            bg: p.divider,
                                            ..Default::default()
                                        })
                                        .show(|_| {});
                                });
                        }

                        f.push_id_int(item_idx as i64);
                        match control {
                            Control::Section(_) => {}
                            Control::Toggle { id, label, active } => {
                                render_toggle_row(
                                    f, design, p, id, label, *active, row_w, triggered,
                                );
                            }
                            Control::Choice {
                                id,
                                label,
                                options,
                                selected,
                            } => {
                                let show_label = !label.is_empty()
                                    && Some(*label) != group.heading
                                    && !(group.items.len() == 1 && group.heading.is_some());
                                render_choice_row(
                                    f, design, p, id, label, options, selected, show_label,
                                    inner_w, triggered,
                                );
                            }
                            Control::Stepper {
                                id,
                                label,
                                value,
                                min,
                                max,
                                step,
                                unit,
                            } => {
                                render_stepper_row(
                                    f, design, p, id, label, *value, *min, *max, *step, unit,
                                    row_w, inner_w, triggered,
                                );
                            }
                            Control::Action { id, label, accent } => {
                                render_action_row(
                                    f, design, p, id, label, *accent, row_w, triggered,
                                );
                            }
                        }
                        f.pop_id();
                    }
                    f.pop_style();
                });
        });
    f.pop_id();
}

#[allow(clippy::too_many_arguments)]
fn render_toggle_row(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    id: &'static str,
    label: &str,
    active: bool,
    row_w: f32,
    triggered: &mut Option<ControlEvent>,
) {
    f.row()
        .with_opts(&LayoutOpts {
            width: row_w,
            min_height: ROW_MIN_H,
            padding: Insets::xy(ROW_PAD_X, ROW_PAD_Y),
            gap: 10.0,
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.text(label)
                .size(design.typography.body)
                .color(p.text)
                .flex(1.0)
                .ellipsis()
                .show();

            // Disable `optics-ui`'s square row-hover wash on the standalone pill
            // switch (`bg_hover = TRANSPARENT`) so hovering never paints a gray
            // box behind the pill.
            f.push_style(
                Style::new()
                    .with_bg(p.switch_track)
                    .with_bg_hover(Color::TRANSPARENT),
            );
            let mut val = active;
            let switch_id = format!("##insp-sw-{id}");
            if f.switch(&switch_id, &mut val) && triggered.is_none() {
                *triggered = Some(ControlEvent::Toggle(id, val));
            }
            f.pop_style();
        });
}

#[allow(clippy::too_many_arguments)]
fn render_choice_row(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    id: &'static str,
    label: &str,
    options: &'static [(&'static str, &'static str)],
    selected: &'static str,
    show_label: bool,
    inner_w: f32,
    triggered: &mut Option<ControlEvent>,
) {
    if options.is_empty() {
        return;
    }

    f.column()
        .with_opts(&LayoutOpts {
            padding: Insets::xy(ROW_PAD_X, ROW_PAD_Y + 2.0),
            gap: 6.0,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show_flat(|f| {
            if show_label {
                f.text(label)
                    .size(design.typography.label)
                    .color(p.text_secondary)
                    .show();
            }

            if options.len() <= 4 {
                let labels: Vec<&str> = options.iter().map(|(_, text)| *text).collect();
                let mut current = options
                    .iter()
                    .position(|(val, _)| *val == selected)
                    .unwrap_or(0);
                let before = current;
                let original = f.theme();
                f.set_theme(
                    original
                        .with_bg(p.sunken)
                        .with_border(p.control_border)
                        .with_disabled(p.text_secondary)
                        .with_accent(p.segment_thumb),
                );
                f.push_style(Style::new().with_bg_hover(p.control_hover));
                f.size_next(inner_w, CONTROL_H);
                SegmentedControl::new(id)
                    .height(CONTROL_H)
                    .show_labels(f, &labels, &mut current);
                f.pop_style();
                f.set_theme(original);
                if current != before
                    && let Some(&(value, _)) = options.get(current)
                    && triggered.is_none()
                {
                    *triggered = Some(ControlEvent::Choice(id, value));
                }
            } else {
                // Multi-row sunken segmented grid for 5+ options (e.g. 6 prompt kinds).
                let cols = 3usize;
                let pad = 2.0;
                let gap = 2.0;
                f.column()
                    .with_opts(&LayoutOpts {
                        width: inner_w,
                        padding: Insets::all(pad),
                        gap,
                        bg: p.sunken,
                        border: p.control_border,
                        border_width: design.strokes.hairline,
                        corner_radii: CornerRadii::uniform(CONTROL_RADIUS),
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show_flat(|f| {
                        let avail = (inner_w - pad * 2.0 - design.strokes.hairline * 2.0).max(60.0);
                        for (row_idx, chunk) in options.chunks(cols).enumerate() {
                            f.push_id_int(row_idx as i64);
                            f.row()
                                .with_opts(&LayoutOpts {
                                    width: avail,
                                    gap,
                                    cross: Align::Center,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    let cell_w = ((avail - gap * (chunk.len() as f32 - 1.0))
                                        / chunk.len() as f32)
                                        .max(24.0);
                                    for &(value, text) in chunk {
                                        let active = value == selected;
                                        let bg = if active {
                                            p.segment_thumb
                                        } else {
                                            Color::TRANSPARENT
                                        };
                                        let fg = if active { p.text } else { p.text_secondary };
                                        let style = Style::new()
                                            .with_bg_hover(if active {
                                                p.segment_thumb
                                            } else {
                                                p.control_hover
                                            })
                                            .with_bg_pressed(p.control_pressed);
                                        let cell_id = format!("seg-{id}-{value}");
                                        let (resp, ()) = f
                                            .row()
                                            .with_opts(&LayoutOpts {
                                                width: cell_w,
                                                height: CONTROL_H - 4.0,
                                                bg,
                                                corner_radii: CornerRadii::uniform(
                                                    CONTROL_RADIUS - 2.0,
                                                ),
                                                align: Align::Center,
                                                cross: Align::Center,
                                                style,
                                                ..Default::default()
                                            })
                                            .id_label(&cell_id, text)
                                            .show(|f| {
                                                f.text(text)
                                                    .size(design.typography.label)
                                                    .weight(if active {
                                                        WEIGHT_SEMIBOLD
                                                    } else {
                                                        WEIGHT_MEDIUM
                                                    })
                                                    .color(fg)
                                                    .show();
                                            });
                                        if resp.clicked && triggered.is_none() {
                                            *triggered = Some(ControlEvent::Choice(id, value));
                                        }
                                    }
                                });
                            f.pop_id();
                        }
                    });
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_stepper_row(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    id: &'static str,
    label: &str,
    value: i32,
    min: i32,
    max: i32,
    step: i32,
    unit: &str,
    row_w: f32,
    inner_w: f32,
    triggered: &mut Option<ControlEvent>,
) {
    let reading = format!("{value}{unit}");
    let span = max.saturating_sub(min);

    // Wide ranges (e.g. 0..=100% battery/OSD) get a smooth native optics-ui slider.
    if span >= 20 {
        f.column()
            .with_opts(&LayoutOpts {
                width: row_w,
                padding: Insets::xy(ROW_PAD_X, ROW_PAD_Y),
                gap: 6.0,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show_flat(|f| {
                f.row()
                    .with_opts(&LayoutOpts {
                        width: inner_w,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.text(label)
                            .size(design.typography.body)
                            .color(p.text)
                            .flex(1.0)
                            .ellipsis()
                            .show();
                        f.text(&reading)
                            .size(design.typography.label)
                            .weight(WEIGHT_MEDIUM)
                            .color(p.text_secondary)
                            .show();
                    });

                let mut val_f = value as f32;
                let slider_id = format!("##insp-sl-{id}");
                let opts = SliderOpts {
                    step: 1.0,
                    vertical: false,
                };
                f.row()
                    .with_opts(&LayoutOpts {
                        width: inner_w,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.flex(1.0);
                        if f.slider_with(&slider_id, &mut val_f, min as f32, max as f32, &opts) {
                            let next = (val_f.round() as i32).clamp(min, max);
                            if next != value && triggered.is_none() {
                                *triggered = Some(ControlEvent::Stepper(id, next));
                            }
                        }
                    });
            });
        return;
    }

    // Small discrete counts (e.g. 1..=12 windows) get a crisp single-border [ − | + ] capsule.
    let can_dec = value > min;
    let can_inc = value < max;

    f.row()
        .with_opts(&LayoutOpts {
            width: row_w,
            min_height: ROW_MIN_H,
            padding: Insets::xy(ROW_PAD_X, ROW_PAD_Y),
            gap: 8.0,
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.text(label)
                .size(design.typography.body)
                .color(p.text)
                .flex(1.0)
                .ellipsis()
                .show();

            f.text(&reading)
                .size(design.typography.label)
                .weight(WEIGHT_MEDIUM)
                .color(p.text_secondary)
                .show();

            let hairline = design.strokes.hairline;
            f.row()
                .with_opts(&LayoutOpts {
                    height: CONTROL_H - 2.0,
                    padding: Insets::all(1.0),
                    bg: p.sunken,
                    border: p.control_border,
                    border_width: hairline,
                    corner_radii: CornerRadii::uniform(CONTROL_RADIUS),
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    let cell_h = CONTROL_H - 4.0 - hairline * 2.0;
                    let dec_style = if can_dec {
                        Style::new()
                            .with_bg_hover(p.control_hover)
                            .with_bg_pressed(p.control_pressed)
                    } else {
                        Style::new()
                            .with_bg_hover(Color::TRANSPARENT)
                            .with_bg_pressed(Color::TRANSPARENT)
                    };
                    let (dec_resp, ()) = f
                        .row()
                        .with_opts(&LayoutOpts {
                            width: 28.0,
                            height: cell_h,
                            corner_radii: CornerRadii::uniform(CONTROL_RADIUS - 2.0),
                            align: Align::Center,
                            cross: Align::Center,
                            style: dec_style,
                            ..Default::default()
                        })
                        .id_label(&format!("dec-{id}"), "Decrease")
                        .show(|f| {
                            f.text("−")
                                .size(design.typography.body)
                                .weight(WEIGHT_MEDIUM)
                                .color(if can_dec { p.text } else { p.text_tertiary })
                                .show();
                        });
                    if dec_resp.clicked && can_dec && triggered.is_none() {
                        *triggered =
                            Some(ControlEvent::Stepper(id, (value - step).clamp(min, max)));
                    }

                    f.column()
                        .with_opts(&LayoutOpts {
                            width: hairline,
                            height: 14.0,
                            bg: p.divider,
                            ..Default::default()
                        })
                        .show(|_| {});

                    let inc_style = if can_inc {
                        Style::new()
                            .with_bg_hover(p.control_hover)
                            .with_bg_pressed(p.control_pressed)
                    } else {
                        Style::new()
                            .with_bg_hover(Color::TRANSPARENT)
                            .with_bg_pressed(Color::TRANSPARENT)
                    };
                    let (inc_resp, ()) = f
                        .row()
                        .with_opts(&LayoutOpts {
                            width: 28.0,
                            height: cell_h,
                            corner_radii: CornerRadii::uniform(CONTROL_RADIUS - 2.0),
                            align: Align::Center,
                            cross: Align::Center,
                            style: inc_style,
                            ..Default::default()
                        })
                        .id_label(&format!("inc-{id}"), "Increase")
                        .show(|f| {
                            f.text("+")
                                .size(design.typography.body)
                                .weight(WEIGHT_MEDIUM)
                                .color(if can_inc { p.text } else { p.text_tertiary })
                                .show();
                        });
                    if inc_resp.clicked && can_inc && triggered.is_none() {
                        *triggered =
                            Some(ControlEvent::Stepper(id, (value + step).clamp(min, max)));
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn render_action_row(
    f: &mut Frame,
    design: &Design,
    p: &SettingsColors,
    id: &'static str,
    label: &str,
    accent: bool,
    row_w: f32,
    triggered: &mut Option<ControlEvent>,
) {
    let (resp, ()) = f
        .row()
        .with_opts(&LayoutOpts {
            width: row_w,
            min_height: ROW_MIN_H,
            padding: Insets::xy(ROW_PAD_X, ROW_PAD_Y),
            gap: 8.0,
            cross: Align::Center,
            bg: Color::TRANSPARENT,
            style: Style::new()
                .with_bg_hover(p.control_hover)
                .with_bg_pressed(p.control_pressed),
            ..Default::default()
        })
        .id_label(&format!("act-{id}"), label)
        .show(|f| {
            f.text(label)
                .size(design.typography.body)
                .weight(if accent { WEIGHT_MEDIUM } else { 400.0 })
                .color(if accent { p.accent_text } else { p.text })
                .flex(1.0)
                .ellipsis()
                .show();

            let original = f.theme();
            f.set_theme(original.with_fg(if accent {
                p.accent_text
            } else {
                p.text_tertiary
            }));
            f.icon(Icon::ChevronRight, 14.0);
            f.set_theme(original);
        });
    if resp.clicked && triggered.is_none() {
        *triggered = Some(ControlEvent::Action(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_renders_right_and_bottom_layouts_with_clean_switch_hover() {
        let controls = vec![
            Control::Section("Sheet"),
            Control::Choice {
                id: "tab",
                label: "Surface",
                options: &[("dial", "Dial"), ("echo", "Echo"), ("closed", "Close")],
                selected: "dial",
            },
            Control::Section("System State"),
            Control::Toggle {
                id: "wifi",
                label: "Wi-Fi",
                active: true,
            },
            Control::Toggle {
                id: "bt",
                label: "Bluetooth",
                active: true,
            },
            Control::Toggle {
                id: "dnd",
                label: "Do Not Disturb",
                active: false,
            },
            Control::Toggle {
                id: "charging",
                label: "Battery Charging",
                active: true,
            },
            Control::Stepper {
                id: "battery",
                label: "Battery",
                value: 64,
                min: 0,
                max: 100,
                step: 10,
                unit: "%",
            },
            Control::Toggle {
                id: "mic_active",
                label: "Mic Recording",
                active: false,
            },
            Control::Section("Notifications"),
            Control::Action {
                id: "post_notif",
                label: "Post Sample Notification",
                accent: false,
            },
            Control::Action {
                id: "clear_notif",
                label: "Clear Notifications",
                accent: false,
            },
            Control::Section("Appearance"),
            Control::Choice {
                id: ID_THEME,
                label: "Theme",
                options: &[("dark", "Dark"), ("light", "Light")],
                selected: "dark",
            },
            Control::Toggle {
                id: ID_HIGH_CONTRAST,
                label: "High Contrast",
                active: false,
            },
        ];

        for (design, visible, seam, size, hover_pt) in [
            (
                Design::dark(),
                true,
                SeamEdge::Left,
                (INSPECTOR_DRAWER_WIDTH, 740),
                Some((275.0_f32, 200.0_f32)), // directly over Wi-Fi switch
            ),
            (Design::dark(), true, SeamEdge::Top, (620, 320), None),
            (
                Design::light(),
                false,
                SeamEdge::Left,
                (INSPECTOR_DRAWER_WIDTH, 740),
                None,
            ),
        ] {
            let mut inspector = InspectorUi::new(2.0).unwrap();
            let mut input = Input::new((size.0 as f32, size.1 as f32), 0.016);
            if let Some((hx, hy)) = hover_pt {
                input.set_cursor(hx, hy);
            }
            // Step a few frames so hover_t reaches 1.0 if hovering a switch.
            for _ in 0..8 {
                let event = inspector
                    .prepare(&input, &design, visible, seam, &controls)
                    .unwrap();
                assert!(event.is_none());
            }

            let pw = size.0 * 2;
            let ph = size.1 * 2;
            let mut canvas = optics_gfx::Canvas::new_cpu(pw, ph, 1.0).unwrap();
            let p = SettingsColors::for_design(&design);
            let (r, g, b, _) = p.rail.components();
            let rail_clear =
                (255u32 << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            let pass = canvas
                .begin_session(
                    (),
                    optics_gfx::CanvasPassOptions {
                        clear: Some(rail_clear),
                        ..Default::default()
                    },
                )
                .unwrap();
            // SAFETY: active CPU pass for this headless InspectorUi.
            unsafe {
                inspector
                    .submit_at(pass.as_raw().cast(), (0.0, 0.0))
                    .unwrap();
            }
            pass.end().unwrap();

            let (_, _, _, pixels) = canvas.read_pixels().unwrap();
            assert!(
                pixels
                    .iter()
                    .any(|&byte| byte != r && byte != g && byte != b)
            );
        }
    }
}
