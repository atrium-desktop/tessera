//! Window composition, page chrome and explicit-apply controls.
use super::*;

impl SettingsHost {
    /// Build one frame of the window at `size` logical pixels.
    pub fn render(&mut self, f: &mut Frame, size: (f32, f32), i18n: &Localizer) {
        let design = *self.design();
        let palette = self.palette();
        let compact = size.0 < COMPACT_BREAKPOINT;
        f.set_theme(palette.theme(&design));
        self.illustration = None;
        self.page_top = 0.0;
        let root = LayoutOpts {
            width: size.0.max(1.0),
            height: size.1.max(1.0),
            bg: palette.canvas,
            ..Default::default()
        };
        if compact {
            // Narrow: a top bar with a page menu replaces the rail, and the
            // page takes the full width.
            f.column().with_opts(&root).show(|f| {
                let bar_h = self.render_top_bar(f, size.0, &design, &palette, i18n);
                self.page_top = bar_h;
                self.render_page(f, (size.0, size.1 - bar_h), true, &design, &palette, i18n);
            });
        } else {
            let sidebar_w = metrics().sidebar_width;
            f.row().with_opts(&root).show(|f| {
                self.render_sidebar(f, (sidebar_w, size.1), &design, &palette, i18n);
                self.render_page(
                    f,
                    (size.0 - sidebar_w, size.1),
                    false,
                    &design,
                    &palette,
                    i18n,
                );
            });
        }
    }

    fn render_page(
        &mut self,
        f: &mut Frame,
        size: (f32, f32),
        compact: bool,
        design: &Design,
        palette: &Palette,
        i18n: &Localizer,
    ) {
        let m = metrics();
        let gutter = if compact {
            m.page_gutter_compact
        } else {
            m.page_gutter
        };
        let page_w = (size.0 - gutter * 2.0).clamp(1.0, m.page_max_width);
        let mut kit = Kit::new(design, i18n, *palette, page_w, self.text_scale());
        kit.zone_event = self.zone_event.take();
        kit.portrait_status = self.portrait_status;
        kit.wallpaper_picked = self.wallpaper_picked.take();
        kit.wallpaper_status = self.wallpaper_status;
        kit.editor = self.editor.as_ref();
        let metadata = self.modules.get(self.selected);
        let explicit = metadata.is_some_and(|module| module.apply_policy == ApplyPolicy::Explicit);
        let mut events = ModuleEvents::default();
        let mut dismiss_notice = false;
        let mut bar = BarAction::None;
        f.column()
            .with_opts(&LayoutOpts {
                width: size.0.max(1.0),
                height: size.1.max(1.0),
                cross: Align::Center,
                ..Default::default()
            })
            .show(|f| {
                f.scroll_area(self.selected.as_str())
                    .flex(1.0)
                    .padding_insets(Insets::trbl(
                        if compact { m.space_xl } else { 28.0 },
                        0.0,
                        40.0,
                        0.0,
                    ))
                    .show(|f| {
                        f.column()
                            .with_opts(&LayoutOpts {
                                width: size.0.max(1.0),
                                cross: Align::Center,
                                ..Default::default()
                            })
                            .show(|f| {
                                f.column()
                                    .with_opts(&LayoutOpts {
                                        width: page_w,
                                        gap: m.space_xl,
                                        cross: Align::Stretch,
                                        ..Default::default()
                                    })
                                    .show(|f| {
                                        let local = metadata
                                            .is_some_and(|m| m.apply_policy == ApplyPolicy::Local);
                                        if self.snapshot.is_none() && !local {
                                            kit.space(f, m.space_xxl);
                                            kit.empty_state(
                                                f,
                                                Glyph::RefreshCw.id(),
                                                i18n.text(Message::ConnectingToDesktop),
                                                "",
                                            );
                                            return;
                                        }
                                        if let Some(module) = metadata
                                            && kit.editor.is_none()
                                        {
                                            kit.page_header(
                                                f,
                                                module.icon,
                                                module.tint,
                                                i18n.text(module.title),
                                                i18n.text(module.summary),
                                            );
                                        }
                                        if !local {
                                            match &self.connection {
                                                Connection::ReadOnly { reason } => {
                                                    kit.callout(
                                                        f,
                                                        &Callout::new(
                                                            "settings-read-only",
                                                            Tone::Warning,
                                                            i18n.text(Message::SettingsReadOnly),
                                                        )
                                                        .detail(reason),
                                                    );
                                                }
                                                Connection::Lost { .. } => {
                                                    kit.callout(
                                                        f,
                                                        &Callout::new(
                                                            "settings-link-lost",
                                                            Tone::Info,
                                                            i18n.text(
                                                                Message::SettingsConnectionLost,
                                                            ),
                                                        ),
                                                    );
                                                }
                                                Connection::Connecting | Connection::Connected => {}
                                            }
                                            if let Some(notice) = &self.notice {
                                                dismiss_notice = kit
                                                    .callout(
                                                        f,
                                                        &Callout::new(
                                                            "settings-rejected",
                                                            Tone::Critical,
                                                            i18n.text(
                                                                Message::SettingsChangeRejected,
                                                            ),
                                                        )
                                                        .detail(&notice.detail)
                                                        .dismissible(),
                                                    )
                                                    .dismissed;
                                            }
                                        }
                                        if let Some(module) = self.modules.module_mut(self.selected)
                                        {
                                            module.render(f, &kit, &mut events);
                                        }
                                    });
                            });
                    });
                if explicit && self.snapshot.is_some() {
                    let state = self.modules.draft_state(self.selected);
                    if state != DraftState::Clean {
                        bar = apply_bar(f, &kit, state);
                    }
                }
            });
        self.illustration = kit.illustration.get();
        self.panel = kit.panel.take();
        self.overlay_open = f.has_open_overlay();
        if dismiss_notice {
            self.notice = None;
        }
        for action in events.actions {
            self.queue(action);
        }
        match bar {
            BarAction::Apply => self.apply_selected(),
            BarAction::Revert => self.revert_selected(),
            BarAction::None => {}
        }
    }
}

/// What the apply bar asked for this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarAction {
    None,
    Apply,
    Revert,
}

/// The floating bar under an explicit-apply page with pending edits: what
/// is pending (or what blocks it), Revert, and Apply.
fn apply_bar(f: &mut Frame, kit: &Kit, state: DraftState) -> BarAction {
    let m = metrics();
    let p = *kit.palette();
    let i18n = kit.i18n();
    let (dot, message, can_apply) = match state {
        DraftState::Invalid(reason) => (p.critical, i18n.text(reason), false),
        DraftState::Dirty | DraftState::Clean => (
            p.accent_text,
            i18n.text(Message::SettingsUnsavedChanges),
            true,
        ),
    };
    let revert = i18n.text(Message::SettingsRevert);
    let apply = i18n.text(Message::SettingsApply);
    let buttons = [revert, apply]
        .iter()
        .map(|label| kit.measure(f, label, kit.body_size()) + 2.0 * m.space_md)
        .sum::<f32>()
        + m.space_md;
    let text_w = (kit.width - m.space_lg - 8.0 - 2.0 * m.space_md - buttons - m.space_sm).max(80.0);
    let mut action = BarAction::None;
    f.row()
        .with_opts(&LayoutOpts {
            padding: Insets::trbl(m.space_sm, 0.0, m.space_lg, 0.0),
            ..Default::default()
        })
        .show(|f| {
            f.row()
                .with_opts(&LayoutOpts {
                    width: kit.width,
                    min_height: kit.scaled(52.0),
                    padding: Insets::trbl(
                        m.space_sm + 2.0,
                        m.space_sm + 2.0,
                        m.space_sm + 2.0,
                        m.space_lg,
                    ),
                    gap: m.space_md,
                    cross: Align::Center,
                    bg: p.elevated,
                    border: p.control_border,
                    border_width: kit.design.strokes.hairline,
                    corner_radii: CornerRadii::uniform(m.card_radius),
                    shadow: p.float_shadow(),
                    ..Default::default()
                })
                .show(|f| {
                    kit.dot(f, dot);
                    kit.prose(
                        f,
                        message,
                        kit.body_size(),
                        if can_apply { p.text } else { p.text_secondary },
                        text_w,
                    );
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.push_style(
                        Style::new()
                            .with_bg(p.control)
                            .with_bg_hover(p.control_hover)
                            .with_bg_pressed(p.control_pressed),
                    );
                    if kit::button(f, kit, revert, false, false) {
                        action = BarAction::Revert;
                    }
                    f.pop_style();
                    if kit::button(f, kit, apply, true, !can_apply) {
                        action = BarAction::Apply;
                    }
                });
        });
    action
}
