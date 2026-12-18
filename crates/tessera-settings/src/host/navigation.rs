//! Wide sidebar and compact page picker share the same fixed module registry.
use super::*;

#[derive(Default)]
pub(super) struct Navigation {
    locale: Option<Localizer>,
    query: String,
    titles: Vec<&'static str>,
    groups: [Vec<ModuleMetadata>; ModuleCategory::ALL.len()],
}

impl Navigation {
    fn refresh(&mut self, modules: &ModuleRegistry, locale: &Localizer, query: &str) {
        if self.locale == Some(*locale) && self.query == query {
            return;
        }
        self.locale = Some(*locale);
        self.query.clear();
        self.query.push_str(query);
        self.titles.clear();
        self.titles
            .extend(modules.metadata().map(|m| locale.text(m.title)));
        for (category, group) in ModuleCategory::ALL.into_iter().zip(&mut self.groups) {
            group.clear();
            group.extend(
                modules
                    .metadata()
                    .filter(|m| m.category == category && m.matches(query, locale)),
            );
        }
    }
}

impl SettingsHost {
    /// The compact window's navigation: the current page in a menu of every
    /// page. Returns the bar's height.
    pub(super) fn render_top_bar(
        &mut self,
        f: &mut Frame,
        width: f32,
        design: &Design,
        palette: &Palette,
        i18n: &Localizer,
    ) -> f32 {
        let m = metrics();
        let p = *palette;
        let kit = Kit::new(design, i18n, p, width, self.text_scale());
        let height = kit.control_height() + 2.0 * m.space_md;
        self.navigation.refresh(&self.modules, i18n, "");
        let mut selected = self
            .modules
            .metadata()
            .position(|page| page.id == self.selected)
            .unwrap_or(0);
        let mut picked = None;
        f.row()
            .with_opts(&LayoutOpts {
                width,
                height,
                padding: Insets::xy(m.page_gutter_compact, m.space_md),
                cross: Align::Center,
                bg: p.rail,
                ..Default::default()
            })
            .show(|f| {
                let menu_w = kit
                    .scaled(m.sidebar_width)
                    .min(width - 2.0 * m.page_gutter_compact);
                if kit::choice(
                    f,
                    &kit,
                    "settings-page-menu",
                    &mut selected,
                    &self.navigation.titles,
                    menu_w,
                    false,
                ) {
                    picked = self.modules.metadata().nth(selected).map(|page| page.id);
                }
            });
        self.focus_search = false;
        if let Some(id) = picked {
            self.select(id);
        }
        height
    }

    pub(super) fn render_sidebar(
        &mut self,
        f: &mut Frame,
        size: (f32, f32),
        design: &Design,
        palette: &Palette,
        i18n: &Localizer,
    ) {
        let m = metrics();
        let p = *palette;
        let kit = Kit::new(design, i18n, p, size.0, self.text_scale());
        let inner_w = (size.0 - 2.0 * m.sidebar_pad).max(1.0);
        let mut picked: Option<ModuleId> = None;
        f.column()
            .with_opts(&LayoutOpts {
                width: size.0,
                height: size.1.max(1.0),
                padding: Insets::trbl(m.space_lg, m.sidebar_pad, m.space_md, m.sidebar_pad),
                bg: p.rail,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                let response = f
                    .field(SEARCH_FIELD_LABEL, &mut self.search)
                    .placeholder(i18n.text(Message::SearchSettings))
                    .leading(Glyph::Search, 14.0)
                    .size(inner_w, kit.control_height() + 2.0)
                    .style(Style::new().with_bg(p.card))
                    .show();
                let submitted = response.changed && response.submitted;
                kit::describe(f, i18n.text(Message::SearchSettings), None, None);
                if submitted {
                    self.activate_first_result(i18n);
                }
                if self.focus_search
                    && let Ok(label) = std::ffi::CString::new(SEARCH_FIELD_LABEL)
                {
                    // Resolve the field's id under the sidebar's current
                    // id scope, while that scope is still on the stack.
                    let raw = f.as_raw();
                    // SAFETY: `raw` is live inside the frame, `label` is
                    // NUL-terminated, and `optics_ui_set_focus` only records an
                    // id for the next build.
                    unsafe {
                        let id = optics_ui::sys::optics_ui_current_id(
                            raw as *const optics_ui::sys::optics_ui,
                            label.as_ptr(),
                        );
                        if id != 0 {
                            optics_ui::sys::optics_ui_set_focus(raw, id);
                        }
                    }
                }
                kit::spacer(f, m.space_lg);
                self.focus_search = false;
                let query = self.search.as_str();
                let query = query.trim();
                self.navigation.refresh(&self.modules, i18n, query);
                let groups = &self.navigation.groups;
                f.flex(1.0);
                f.scroll("settings-sidebar-scroll", |f| {
                    f.column()
                        .with_opts(&LayoutOpts {
                            width: inner_w,
                            gap: 2.0,
                            cross: Align::Stretch,
                            ..Default::default()
                        })
                        .show(|f| {
                            if groups.iter().all(Vec::is_empty) {
                                f.row()
                                    .with_opts(&LayoutOpts {
                                        padding: Insets::xy(m.space_sm, m.space_sm),
                                        ..Default::default()
                                    })
                                    .show(|f| {
                                        kit.prose(
                                            f,
                                            i18n.text(Message::NoMatchingSettings),
                                            kit.caption_size(),
                                            p.text_tertiary,
                                            inner_w - 2.0 * m.space_sm,
                                        );
                                    });
                                return;
                            }
                            let searching = !query.is_empty();
                            // Rows wash on hover and press in the rail's own
                            // tones, not the control tones of a card.
                            f.push_style(
                                Style::new()
                                    .with_bg_hover(p.nav_hover)
                                    .with_bg_pressed(p.nav_pressed),
                            );
                            let mut first = true;
                            for (category, group) in ModuleCategory::ALL.into_iter().zip(groups) {
                                if group.is_empty() {
                                    continue;
                                }
                                if !first {
                                    kit::spacer(f, m.space_md);
                                }
                                first = false;
                                if !searching {
                                    f.row()
                                        .with_opts(&LayoutOpts {
                                            min_height: kit.scaled(22.0),
                                            padding: Insets::xy(m.space_sm, 0.0),
                                            cross: Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|f| {
                                            kit.label(
                                                f,
                                                i18n.text(category.title()),
                                                kit.eyebrow_size(),
                                                weight::SEMIBOLD,
                                                p.text_tertiary,
                                            );
                                        });
                                }
                                f.for_each(
                                    group,
                                    |module| module.id.as_str(),
                                    |f, module| {
                                        if nav_row(
                                            f,
                                            &kit,
                                            module,
                                            self.selected == module.id,
                                            inner_w,
                                        ) {
                                            picked = Some(module.id);
                                        }
                                    },
                                );
                            }
                            f.pop_style();
                        });
                });
            });
        if let Some(id) = picked {
            self.select(id);
        }
    }
}
/// One sidebar entry: the page title alone, as in the Optics showcase rail
/// (the page's identity tile lives in its header; see the kit's glyph
/// budget). Returns whether it was clicked.
fn nav_row(f: &mut Frame, kit: &Kit, module: &ModuleMetadata, selected: bool, width: f32) -> bool {
    let m = metrics();
    let p = kit.palette;
    let title = kit.i18n.text(module.title);
    let (response, ()) = f
        .row()
        .with_opts(&LayoutOpts {
            min_height: kit.scaled(m.nav_row_height),
            padding: Insets::xy(m.space_sm, 0.0),
            corner_radii: CornerRadii::uniform(m.control_radius),
            cross: Align::Center,
            bg: if selected {
                p.nav_selected
            } else {
                Color::TRANSPARENT
            },
            ..Default::default()
        })
        .id_label("settings-nav", title)
        .show(|f| {
            f.text(title)
                .size(kit.body_size())
                .weight(if selected {
                    weight::SEMIBOLD
                } else {
                    weight::REGULAR
                })
                .color(if selected { p.text } else { p.text_secondary })
                .max_width((width - 2.0 * m.space_sm).max(1.0))
                .ellipsis()
                .show();
        });
    response.clicked && !selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_follow_search_locale_and_compact_navigation() {
        let modules = builtin_modules();
        let mut nav = Navigation::default();
        let en = Localizer::new("en");
        let zh = Localizer::new("zh-CN");
        nav.refresh(&modules, &en, "dock");
        assert!(nav.groups.iter().flatten().any(|m| m.id.as_str() == "dock"));
        nav.refresh(&modules, &en, "zzzz");
        assert!(nav.groups.iter().all(Vec::is_empty));
        let english = nav.titles.clone();
        nav.refresh(&modules, &zh, "zzzz");
        assert_ne!(english, nav.titles);
        nav.refresh(&modules, &zh, "");
        assert_eq!(nav.titles.len(), modules.len());
        assert_eq!(nav.groups.iter().flatten().count(), modules.len());
        for (category, group) in ModuleCategory::ALL.into_iter().zip(&nav.groups) {
            assert!(group.iter().all(|item| item.category == category));
        }
    }
}
