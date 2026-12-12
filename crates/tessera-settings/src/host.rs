//! The Settings window's model and layout, independent of Wayland, the GPU,
//! and the IPC transport.
//!
//! [`SettingsHost`] owns the module registry, the authoritative snapshot, the
//! navigation and search state, and the outbox of intents waiting to be sent.
//! The binary feeds it snapshots and transport outcomes and drains its outbox;
//! everything here is plain state, so it is exercised by unit tests without a
//! compositor.

use optics_ui::{Align, Color, CornerRadii, Frame, Insets, LayoutOpts, Style, TextBuf};
use tessera_design::Design;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::{Contrast, SettingsAction, SettingsSnapshot};
use tessera_i18n::{Localizer, Message};

use crate::catalog::builtin_modules;
use crate::kit::{self, Callout, Kit, Palette, Tone, metrics, weight};
use crate::module::{
    ApplyPolicy, DraftState, ModuleAvailability, ModuleCategory, ModuleEvents, ModuleId,
    ModuleMetadata, ModuleRegistry,
};

/// Below this window width the sidebar becomes a top bar with a page menu.
pub const COMPACT_BREAKPOINT: f32 = metrics().compact_breakpoint;
/// Explicit widget id of the search field, also used by the host to focus it (Ctrl+F).
pub const SEARCH_FIELD_LABEL: &str = "settings-search";

/// Whether the compositor link is usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// The first snapshot has not arrived yet.
    Connecting,
    /// Snapshots arrive and intents are accepted.
    Connected,
    /// The link dropped; the worker is retrying. Edits are held, not lost.
    Lost { reason: String },
    /// Settings are readable but this executable may not change them (the
    /// compositor refused it the Settings scope).
    ReadOnly { reason: String },
}

/// A transient message above the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub detail: String,
}

/// One queued intent with the snapshot revision it was drafted against.
pub type Outgoing = (Option<u64>, SettingsAction);

pub struct SettingsHost {
    modules: ModuleRegistry,
    snapshot: Option<SettingsSnapshot>,
    design: Design,
    selected: ModuleId,
    search: TextBuf,
    /// A Ctrl+F request waiting for the next sidebar build, where the search
    /// field's scoped optics-ui id is known.
    focus_search: bool,
    /// A menu or popover was open when the last frame finished building.
    overlay_open: bool,
    connection: Connection,
    notice: Option<Notice>,
    outbox: Vec<Outgoing>,
}

impl SettingsHost {
    /// A host showing `initial` when it names a module, otherwise the first
    /// available one.
    pub fn new(initial: Option<&str>) -> Self {
        Self::with_modules(builtin_modules(), initial)
    }

    pub fn with_modules(modules: ModuleRegistry, initial: Option<&str>) -> Self {
        let fallback = modules
            .metadata()
            .find(|module| module.availability == ModuleAvailability::Available)
            .or_else(|| modules.metadata().next())
            .map_or(ModuleId::new(""), |module| module.id);
        let selected = initial
            .and_then(|id| modules.resolve(id))
            .unwrap_or(fallback);
        Self {
            modules,
            snapshot: None,
            design: Design::dark(),
            selected,
            search: TextBuf::new(128, ""),
            focus_search: false,
            overlay_open: false,
            connection: Connection::Connecting,
            notice: None,
            outbox: Vec::new(),
        }
    }

    pub fn selected(&self) -> ModuleId {
        self.selected
    }

    pub fn design(&self) -> &Design {
        &self.design
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn snapshot(&self) -> Option<&SettingsSnapshot> {
        self.snapshot.as_ref()
    }

    /// Accessibility text scale from the authoritative preferences.
    pub fn text_scale(&self) -> f32 {
        self.snapshot
            .as_ref()
            .map_or(1.0, |snapshot| snapshot.preferences.text_scale as f32)
    }

    pub fn reduced_motion(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.preferences.reduced_motion)
    }

    /// Navigate to a deep-link target. Returns whether it resolved.
    pub fn navigate(&mut self, id: &str) -> bool {
        match self.modules.resolve(id) {
            Some(id) => {
                self.select(id);
                true
            }
            None => false,
        }
    }

    fn select(&mut self, id: ModuleId) {
        if self.selected != id {
            self.selected = id;
            self.notice = None;
        }
    }

    /// Fold in a newer authoritative snapshot. Older or equal revisions are
    /// ignored so a late reply cannot roll the page back.
    pub fn apply_snapshot(&mut self, snapshot: SettingsSnapshot) {
        if self
            .snapshot
            .as_ref()
            .is_some_and(|current| current.revision > snapshot.revision)
        {
            return;
        }
        self.design = Design::for_scheme(snapshot.preferences.color_scheme);
        self.modules.update_settings(&snapshot);
        self.snapshot = Some(snapshot);
        if !matches!(self.connection, Connection::ReadOnly { .. }) {
            self.connection = Connection::Connected;
        }
    }

    /// A connection was (re-)established, writable or read-only.
    pub fn linked(&mut self, read_only: Option<String>) {
        self.connection = match read_only {
            Some(reason) => Connection::ReadOnly { reason },
            None => Connection::Connected,
        };
    }

    pub fn connection_lost(&mut self, reason: String) {
        self.connection = Connection::Lost { reason };
    }

    /// A sent intent was refused by the compositor. The worker follows up with
    /// a fresh snapshot, which resets the module's draft.
    pub fn rejected(&mut self, detail: String) {
        self.notice = Some(Notice { detail });
    }

    /// Queue an intent, keeping only the newest draft of each kind: instant
    /// controls emit one intent per change while a slider drags, and only the
    /// final value needs to travel.
    ///
    /// When a single UI commit emits multiple distinct actions (for example
    /// `SetDesktopPreferences` followed by `SetWallpaper`), each succeeding
    /// action expects the revision produced by the previous one so the batch
    /// applies cleanly instead of colliding on a stale revision.
    pub fn queue(&mut self, action: SettingsAction) {
        let base_revision = self.snapshot.as_ref().map(|snapshot| snapshot.revision);
        self.outbox.retain(|(_, queued)| {
            std::mem::discriminant(queued) != std::mem::discriminant(&action)
        });
        self.outbox.push((base_revision, action));
        if let Some(base) = base_revision {
            for (index, (expected, _)) in self.outbox.iter_mut().enumerate() {
                *expected = Some(base.saturating_add(index as u64));
            }
        }
    }

    /// Drain the intents to send. Nothing leaves while the link is down; the
    /// coalesced drafts wait for the reconnect. A read-only link still
    /// receives them, so each is refused visibly and its draft reset.
    pub fn take_outbox(&mut self) -> Vec<Outgoing> {
        match self.connection {
            Connection::Connected | Connection::ReadOnly { .. } => std::mem::take(&mut self.outbox),
            Connection::Connecting | Connection::Lost { .. } => Vec::new(),
        }
    }

    pub fn has_outbox(&self) -> bool {
        !self.outbox.is_empty()
    }

    /// Modules the sidebar lists for the current query, in registry order.
    pub fn visible_modules(&self, i18n: &Localizer) -> Vec<ModuleMetadata> {
        let query = self.search.as_str();
        self.modules
            .metadata()
            .filter(|module| module.matches(&query, i18n))
            .collect()
    }

    /// Select the first search result (Enter in the search field).
    pub fn activate_first_result(&mut self, i18n: &Localizer) -> bool {
        match self.visible_modules(i18n).first() {
            Some(module) => {
                self.select(module.id);
                true
            }
            None => false,
        }
    }

    /// Focus the search field on the next frame. The request is applied while
    /// the sidebar builds, because optics-ui widget ids are scoped to their
    /// container and cannot be resolved from outside the frame.
    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    /// Escape, before the frame sees it. An open menu is the innermost
    /// transient and is dismissed first (by optics-ui, so the key passes
    /// through); otherwise Escape clears the search query. Returns whether
    /// the host consumed the key.
    pub fn escape(&mut self) -> bool {
        !self.overlay_open && self.clear_search()
    }

    /// Clear the search query. Returns whether there was one.
    pub fn clear_search(&mut self) -> bool {
        if self.search.as_str().is_empty() {
            return false;
        }
        self.search.set("");
        true
    }

    #[cfg(test)]
    fn set_search(&mut self, query: &str) {
        self.search.set(query);
    }

    #[cfg(test)]
    fn search_query(&self) -> String {
        self.search.as_str().into_owned()
    }

    /// Whether the desktop asks for high contrast. The compositor honors
    /// either preference, so the Settings window does too.
    pub fn high_contrast(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.preferences.contrast == Contrast::High
                || snapshot.preferences.accessibility.visual.high_contrast
        })
    }

    fn palette(&self) -> Palette {
        let contrast = if self.high_contrast() {
            Contrast::High
        } else {
            Contrast::Normal
        };
        Palette::for_design(&self.design, contrast)
    }

    /// The window's canvas color, for the swapchain clear.
    pub fn background(&self) -> Color {
        self.palette().canvas
    }

    /// Apply the selected explicit page's draft (the apply bar's Apply).
    fn apply_selected(&mut self) {
        let mut events = ModuleEvents::default();
        if let Some(module) = self.modules.module_mut(self.selected) {
            module.apply(&mut events);
        }
        for action in events.actions {
            self.queue(action);
        }
    }

    /// Discard the selected explicit page's draft (the apply bar's Revert).
    fn revert_selected(&mut self) {
        if let Some(module) = self.modules.module_mut(self.selected) {
            module.revert();
        }
    }

    /// Build one frame of the window at `size` logical pixels.
    pub fn render(&mut self, f: &mut Frame, size: (f32, f32), i18n: &Localizer) {
        let design = self.design;
        let palette = self.palette();
        let compact = size.0 < COMPACT_BREAKPOINT;
        f.set_theme(palette.theme(&design));
        // Read at the end of the previous build, before this one changes it.
        self.overlay_open = f.has_open_overlay();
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

    /// The compact window's navigation: the current page in a menu of every
    /// page. Returns the bar's height.
    fn render_top_bar(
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
        let pages: Vec<ModuleMetadata> = self.modules.metadata().collect();
        let titles: Vec<&str> = pages.iter().map(|page| i18n.text(page.title)).collect();
        let mut selected = pages
            .iter()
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
                    &titles,
                    menu_w,
                    false,
                ) {
                    picked = pages.get(selected).map(|page| page.id);
                }
            });
        self.focus_search = false;
        if let Some(id) = picked {
            self.select(id);
        }
        height
    }

    fn render_sidebar(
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
                let visible = self.visible_modules(i18n);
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
                            if visible.is_empty() {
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
                            let searching = !self.search.as_str().trim().is_empty();
                            // Rows wash on hover and press in the rail's own
                            // tones, not the control tones of a card.
                            f.push_style(
                                Style::new()
                                    .with_bg_hover(p.nav_hover)
                                    .with_bg_pressed(p.nav_pressed),
                            );
                            let mut first = true;
                            for category in ModuleCategory::ALL {
                                let group: Vec<_> = visible
                                    .iter()
                                    .filter(|module| module.category == category)
                                    .collect();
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
                                for module in group {
                                    if nav_row(f, &kit, module, self.selected == module.id, inner_w)
                                    {
                                        picked = Some(module.id);
                                    }
                                }
                            }
                            f.pop_style();
                        });
                });
            });
        if let Some(id) = picked {
            self.select(id);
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
        let kit = Kit::new(design, i18n, *palette, page_w, self.text_scale());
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
                f.flex(1.0);
                f.scroll("settings-page-scroll", |f| {
                    f.column()
                        .with_opts(&LayoutOpts {
                            width: size.0.max(1.0),
                            padding: Insets::trbl(
                                if compact { m.space_xl } else { 28.0 },
                                0.0,
                                40.0,
                                0.0,
                            ),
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
                                    if self.snapshot.is_none() {
                                        kit.space(f, m.space_xxl);
                                        kit.empty_state(
                                            f,
                                            Glyph::RefreshCw.id(),
                                            i18n.text(Message::ConnectingToDesktop),
                                            "",
                                        );
                                        return;
                                    }
                                    if let Some(module) = metadata {
                                        kit.page_header(
                                            f,
                                            module.icon,
                                            module.tint,
                                            i18n.text(module.title),
                                            i18n.text(module.summary),
                                        );
                                    }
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
                                                    i18n.text(Message::SettingsConnectionLost),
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
                                                    i18n.text(Message::SettingsChangeRejected),
                                                )
                                                .detail(&notice.detail)
                                                .dismissible(),
                                            )
                                            .dismissed;
                                    }
                                    if let Some(module) = self.modules.module_mut(self.selected) {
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

/// One sidebar entry: the page title alone, as in the Optics showcase rail
/// (the page's identity tile lives in its header; see the kit's glyph
/// budget). Returns whether it was clicked.
fn nav_row(f: &mut Frame, kit: &Kit, module: &ModuleMetadata, selected: bool, width: f32) -> bool {
    let m = metrics();
    let p = kit.palette;
    let title = kit.i18n.text(module.title);
    let unavailable = module.availability == ModuleAvailability::BackendUnavailable;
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
        .id_label(&format!("settings-nav-{}", module.id.as_str()), title)
        .show(|f| {
            f.text(title)
                .size(kit.body_size())
                .weight(if selected {
                    weight::SEMIBOLD
                } else {
                    weight::REGULAR
                })
                .color(if selected {
                    p.text
                } else if unavailable {
                    p.text_tertiary
                } else {
                    p.text_secondary
                })
                .max_width((width - 2.0 * m.space_sm).max(1.0))
                .ellipsis()
                .show();
        });
    response.clicked && !selected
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
        DraftState::Dirty | DraftState::Clean => {
            (p.accent, i18n.text(Message::SettingsUnsavedChanges), true)
        }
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

#[cfg(test)]
mod tests {
    use optics_ui::sys;
    use tessera_desktop::settings::{DockSettings, IdleSettings};

    use super::*;

    /// One node of the presented accessibility tree.
    #[derive(Debug, Clone)]
    struct A11yNode {
        role: sys::optics_ui_role,
        name: String,
        value: String,
        description: String,
        flags: u32,
        bounds: (f32, f32, f32, f32),
    }

    fn c_text(text: *const std::os::raw::c_char) -> String {
        if text.is_null() {
            String::new()
        } else {
            // SAFETY: optics-ui hands out NUL-terminated arena strings that
            // live for the duration of the walk.
            unsafe { std::ffi::CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        }
    }

    unsafe extern "C" fn collect(
        semantics: *const sys::optics_ui_semantics,
        bounds: sys::optics_gfx_rect,
        _id: sys::optics_ui_id,
        _parent: sys::optics_ui_id,
        user: *mut std::ffi::c_void,
    ) {
        // SAFETY: `user` is the `Vec` passed to the walk below, and
        // `semantics` is valid for this callback.
        let (nodes, s) = unsafe { (&mut *user.cast::<Vec<A11yNode>>(), &*semantics) };
        nodes.push(A11yNode {
            role: s.role,
            name: c_text(s.name),
            value: c_text(s.value),
            description: c_text(s.description),
            flags: s.flags,
            bounds: (bounds.x, bounds.y, bounds.w, bounds.h),
        });
    }

    /// Build one frame, present it, and return its accessibility tree.
    fn present(
        ui: &mut optics_ui::Ui,
        host: &mut SettingsHost,
        input: &optics_ui::Input,
        size: (f32, f32),
        i18n: &Localizer,
    ) -> Vec<A11yNode> {
        ui.frame(input, |f| host.render(f, size, i18n));
        let snapshot = ui.snapshot().unwrap();
        ui.activate(&snapshot).unwrap();
        let mut nodes: Vec<A11yNode> = Vec::new();
        // SAFETY: the ui is live; `collect` only touches `nodes`.
        unsafe {
            sys::optics_ui_accessibility_walk(
                ui.as_raw(),
                Some(collect),
                std::ptr::from_mut(&mut nodes).cast(),
            );
        }
        nodes
    }

    fn snapshot(revision: u64) -> SettingsSnapshot {
        SettingsSnapshot {
            revision,
            ..SettingsSnapshot::default()
        }
    }

    fn connected() -> SettingsHost {
        let mut host = SettingsHost::new(None);
        host.apply_snapshot(snapshot(1));
        host
    }

    fn role_is(node: &A11yNode, role: sys::optics_ui_role) -> bool {
        node.role == role
    }

    fn click(at: (f32, f32), size: (f32, f32), phase: u8) -> optics_ui::Input {
        let mut input = optics_ui::Input::new(size, 0.016);
        input.set_cursor(at.0, at.1);
        match phase {
            1 => {
                input.set_mouse_down(optics_ui::MouseButton::Left, true);
                input.set_mouse_pressed(optics_ui::MouseButton::Left, true);
            }
            2 => {
                input.set_mouse_released(optics_ui::MouseButton::Left, true);
            }
            _ => {}
        }
        input
    }

    /// Hover, press, and release at `at`, returning the tree after release.
    fn click_at(
        ui: &mut optics_ui::Ui,
        host: &mut SettingsHost,
        at: (f32, f32),
        size: (f32, f32),
        i18n: &Localizer,
    ) -> Vec<A11yNode> {
        for phase in 0..3 {
            present(ui, host, &click(at, size, phase), size, i18n);
        }
        present(ui, host, &optics_ui::Input::new(size, 0.016), size, i18n)
    }

    fn center(node: &A11yNode) -> (f32, f32) {
        (
            node.bounds.0 + node.bounds.2 * 0.5,
            node.bounds.1 + node.bounds.3 * 0.5,
        )
    }

    #[test]
    fn hot_zones_can_clear_the_shared_action_and_apply_once() {
        use sys::optics_ui_role as role;
        use tessera_desktop::hot_zone::{EdgePosition, HotZoneSlot};
        let size = (1080., 820.);
        let i18n = Localizer::new("en-US");
        let mut host = connected();
        assert!(host.navigate("hot-zones"));
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let action = nodes
            .iter()
            .find(|n| {
                role_is(n, role::OPTICS_UI_ROLE_DISCLOSURE)
                    && n.name == i18n.text(Message::Notifications)
            })
            .expect("right click opens Notifications");
        let menu = click_at(&mut ui, &mut host, center(action), size, &i18n);
        let empty = menu
            .iter()
            .find(|n| {
                role_is(n, role::OPTICS_UI_ROLE_MENUITEM) && n.name == i18n.text(Message::ZoneEmpty)
            })
            .expect("choose Unassigned");
        click_at(&mut ui, &mut host, center(empty), size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        assert!(!host.has_outbox());
        let apply = nodes
            .iter()
            .find(|n| {
                role_is(n, role::OPTICS_UI_ROLE_BUTTON)
                    && n.name == i18n.text(Message::SettingsApply)
            })
            .expect("an explicit edit");
        click_at(&mut ui, &mut host, center(apply), size, &i18n);
        let out = host.take_outbox();
        let [
            (
                Some(1),
                SettingsAction::SetHotZones {
                    bindings: Some(bindings),
                },
            ),
        ] = out.as_slice()
        else {
            panic!("unexpected edit {out:?}")
        };
        let shared = bindings
            .iter()
            .find(|b| b.slot == HotZoneSlot::Top && b.position == EdgePosition::End)
            .unwrap();
        assert_eq!(shared.secondary, None);
        assert_eq!(bindings.len(), 6);
    }

    #[test]
    fn every_control_has_an_accessible_name_on_every_page() {
        use sys::optics_ui_role as role;
        let i18n = Localizer::new("en-US");
        for size in [(1080.0, 760.0), (560.0, 720.0)] {
            let mut host = connected();
            let pages: Vec<_> = host.visible_modules(&i18n).iter().map(|m| m.id).collect();
            let mut ui = optics_ui::Ui::headless().unwrap();
            let idle = optics_ui::Input::new(size, 0.016);
            for page in pages {
                host.navigate(page.as_str());
                present(&mut ui, &mut host, &idle, size, &i18n);
                for node in present(&mut ui, &mut host, &idle, size, &i18n) {
                    let interactive = [
                        role::OPTICS_UI_ROLE_BUTTON,
                        role::OPTICS_UI_ROLE_CHECKBOX,
                        role::OPTICS_UI_ROLE_SLIDER,
                        role::OPTICS_UI_ROLE_TEXTFIELD,
                        role::OPTICS_UI_ROLE_DISCLOSURE,
                    ]
                    .contains(&node.role);
                    if interactive {
                        assert!(
                            !node.name.trim().is_empty() && !node.name.starts_with("##"),
                            "{} at {size:?}: unnamed {node:?}",
                            page.as_str()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn controls_carry_their_row_title_and_subtitle() {
        use sys::optics_ui_role as role;
        let i18n = Localizer::new("en-US");
        let size = (1080.0, 760.0);
        let mut host = connected();
        host.navigate("appearance");
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let motion = nodes
            .iter()
            .find(|node| role_is(node, role::OPTICS_UI_ROLE_CHECKBOX))
            .expect("the reduced-motion switch");
        assert_eq!(motion.name, i18n.text(Message::ReducedMotion));
        assert_eq!(
            motion.description,
            i18n.text(Message::ReducedMotionDescription)
        );
        assert!(nodes.iter().any(|node| {
            role_is(node, role::OPTICS_UI_ROLE_TEXTFIELD)
                && node.name == i18n.text(Message::AccentColor)
        }));
        // A slider reads out the same formatted value the row shows.
        let full = present(
            &mut ui,
            &mut host,
            &{
                let mut input = optics_ui::Input::new(size, 0.016);
                input.set_scroll_pixels(0.0, -4000.0);
                input.set_cursor(700.0, 400.0);
                input
            },
            size,
            &i18n,
        );
        let text_scale = full
            .iter()
            .chain(nodes.iter())
            .find(|node| {
                role_is(node, role::OPTICS_UI_ROLE_SLIDER)
                    && node.name == i18n.text(Message::TextScale)
            })
            .expect("the text-scale slider");
        assert_eq!(text_scale.value, "100%");
    }

    #[test]
    fn a_menu_opens_below_its_trigger_and_works_from_the_keyboard() {
        use sys::optics_ui_role as role;
        let i18n = Localizer::new("en-US");
        let size = (1080.0, 760.0);
        let mut host = connected();
        host.navigate("appearance");
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let trigger = nodes
            .iter()
            .find(|node| role_is(node, role::OPTICS_UI_ROLE_DISCLOSURE))
            .expect("the material menu")
            .clone();

        let nodes = click_at(&mut ui, &mut host, center(&trigger), size, &i18n);
        let menu = nodes
            .iter()
            .find(|node| role_is(node, role::OPTICS_UI_ROLE_MENU))
            .expect("the menu opens on click");
        let trigger_bottom = trigger.bounds.1 + trigger.bounds.3;
        assert!(
            menu.bounds.1 >= trigger_bottom - 1.0,
            "the menu covers its trigger: {menu:?} over {trigger:?}"
        );
        assert!(menu.bounds.0 >= 0.0 && menu.bounds.0 + menu.bounds.2 <= size.0);
        let items: Vec<_> = nodes
            .iter()
            .filter(|node| role_is(node, role::OPTICS_UI_ROLE_MENUITEM))
            .collect();
        assert_eq!(items.len(), 4, "one item per material");
        let selected_flag = sys::OPTICS_UI_A11Y_SELECTED as u32;
        assert_eq!(
            items
                .iter()
                .filter(|item| item.flags & selected_flag != 0)
                .count(),
            1,
            "exactly the current material is marked selected"
        );

        // Down, then Return, picks the next material from the keyboard.
        let mut down = optics_ui::Input::new(size, 0.016);
        down.push_key(optics_ui::key::DOWN, true, false);
        present(&mut ui, &mut host, &down, size, &i18n);
        let mut enter = optics_ui::Input::new(size, 0.016);
        enter.push_key(optics_ui::key::RETURN, true, false);
        present(&mut ui, &mut host, &enter, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        assert!(
            !nodes
                .iter()
                .any(|node| role_is(node, role::OPTICS_UI_ROLE_MENU)),
            "choosing closes the menu"
        );
        assert_eq!(
            host.modules.draft_state(host.selected()),
            DraftState::Dirty,
            "the keyboard choice reached the draft"
        );
    }

    #[test]
    fn the_display_picker_locks_while_a_display_has_pending_edits() {
        use crate::modules::display::tests::output;
        use sys::optics_ui_role as role;
        let i18n = Localizer::new("en-US");
        let size = (1080.0, 760.0);
        let mut host = SettingsHost::new(Some("display"));
        let mut first = snapshot(1);
        first.display = tessera_desktop::settings::DisplayStatus {
            configurable: true,
            topology: tessera_desktop::output::DisplayTopology::Auto,
            outputs: vec![
                output("eDP-1", 0, 0, 1920, 1080),
                output("DP-1", 1920, 0, 2560, 1440),
            ],
            vrr_modes: Default::default(),
            error: None,
            pending_revert_seconds: None,
        };
        host.apply_snapshot(first);
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let tiles = |nodes: &[A11yNode]| {
            nodes
                .iter()
                .filter(|node| {
                    role_is(node, role::OPTICS_UI_ROLE_BUTTON)
                        && (node.name == "eDP-1" || node.name == "DP-1")
                })
                .count()
        };
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        assert_eq!(tiles(&nodes), 2, "a clean editor can switch displays");

        // Edit the shown display: click near the high end of its scale slider.
        let scale = nodes
            .iter()
            .find(|node| role_is(node, role::OPTICS_UI_ROLE_SLIDER))
            .expect("the scale slider")
            .clone();
        let right = (
            scale.bounds.0 + scale.bounds.2 - 2.0,
            scale.bounds.1 + scale.bounds.3 * 0.5,
        );
        click_at(&mut ui, &mut host, right, size, &i18n);
        assert_eq!(host.modules.draft_state(host.selected()), DraftState::Dirty);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        assert_eq!(
            tiles(&nodes),
            1,
            "only the display being edited stays interactive until apply or revert"
        );
    }

    #[test]
    fn escape_closes_an_open_menu_before_clearing_the_search() {
        use sys::optics_ui_role as role;
        let i18n = Localizer::new("en-US");
        let size = (1080.0, 760.0);
        let mut host = connected();
        host.navigate("appearance");
        host.set_search("a");
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let trigger = nodes
            .iter()
            .find(|node| role_is(node, role::OPTICS_UI_ROLE_DISCLOSURE))
            .unwrap()
            .clone();
        click_at(&mut ui, &mut host, center(&trigger), size, &i18n);
        present(&mut ui, &mut host, &idle, size, &i18n);
        assert!(!host.escape(), "the open menu takes Escape");
        assert_eq!(host.search_query(), "a");
        let mut escape = optics_ui::Input::new(size, 0.016);
        escape.push_key(optics_ui::key::ESCAPE, true, false);
        present(&mut ui, &mut host, &escape, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        assert!(
            !nodes
                .iter()
                .any(|node| role_is(node, role::OPTICS_UI_ROLE_MENU))
        );
        assert!(host.escape(), "with no menu open, Escape clears the search");
        assert_eq!(host.search_query(), "");
    }

    #[test]
    fn controls_grow_with_the_text_scale() {
        use sys::optics_ui_role as role;
        let i18n = Localizer::new("en-US");
        let size = (1080.0, 760.0);
        let height_at = |scale: f64| {
            let mut host = SettingsHost::new(Some("appearance"));
            let mut first = snapshot(1);
            first.preferences.text_scale = scale;
            host.apply_snapshot(first);
            let mut ui = optics_ui::Ui::headless().unwrap();
            ui.set_text_scale(host.text_scale());
            let idle = optics_ui::Input::new(size, 0.016);
            present(&mut ui, &mut host, &idle, size, &i18n);
            present(&mut ui, &mut host, &idle, size, &i18n)
                .into_iter()
                .find(|node| role_is(node, role::OPTICS_UI_ROLE_DISCLOSURE))
                .map(|node| node.bounds.3)
                .unwrap()
        };
        let normal = height_at(1.0);
        let large = height_at(2.0);
        assert!(
            large >= normal * 1.9,
            "a menu trigger must grow with its text: {normal} -> {large}"
        );
    }

    #[test]
    fn either_contrast_preference_strengthens_the_window() {
        let mut host = connected();
        assert!(!host.high_contrast());
        let mut high = snapshot(2);
        high.preferences.accessibility.visual.high_contrast = true;
        host.apply_snapshot(high);
        assert!(host.high_contrast());
        let mut high = snapshot(3);
        high.preferences.contrast = tessera_desktop::settings::Contrast::High;
        host.apply_snapshot(high);
        assert!(host.high_contrast());
        assert!(host.palette().high_contrast);
    }

    #[test]
    fn opens_on_the_deep_linked_module() {
        assert_eq!(
            SettingsHost::new(Some("power")).selected(),
            ModuleId::new("power")
        );
    }

    #[test]
    fn an_unknown_deep_link_falls_back_to_the_first_available_module() {
        assert_eq!(
            SettingsHost::new(Some("nope")).selected(),
            ModuleId::new("display")
        );
    }

    #[test]
    fn navigation_reports_whether_the_target_resolved() {
        let mut host = connected();
        assert!(host.navigate("Dock"));
        assert_eq!(host.selected(), ModuleId::new("dock"));
        assert!(!host.navigate("missing"));
        assert_eq!(host.selected(), ModuleId::new("dock"));
    }

    #[test]
    fn older_snapshots_never_roll_the_page_back() {
        let mut host = connected();
        host.apply_snapshot(snapshot(5));
        host.apply_snapshot(snapshot(3));
        assert_eq!(host.snapshot().map(|s| s.revision), Some(5));
    }

    #[test]
    fn the_outbox_keeps_the_newest_draft_of_each_kind() {
        let mut host = connected();
        let idle = |dim| SettingsAction::SetIdle {
            settings: IdleSettings {
                dim_after_seconds: dim,
                ..IdleSettings::default()
            },
        };
        host.queue(idle(10));
        host.queue(SettingsAction::SetDock {
            settings: DockSettings::default(),
        });
        host.queue(idle(20));
        let out = host.take_outbox();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, Some(1));
        assert!(matches!(out[0].1, SettingsAction::SetDock { .. }));
        assert_eq!(out[1], (Some(2), idle(20)));
        assert!(host.take_outbox().is_empty());
    }

    #[test]
    fn nothing_leaves_while_the_link_is_down_and_drafts_survive() {
        let mut host = connected();
        host.connection_lost("socket closed".into());
        host.queue(SettingsAction::SetDock {
            settings: DockSettings::default(),
        });
        assert!(host.take_outbox().is_empty());
        assert!(host.has_outbox());
        host.apply_snapshot(snapshot(2));
        assert_eq!(host.take_outbox().len(), 1);
    }

    #[test]
    fn a_read_only_link_survives_snapshots_and_still_drains_drafts() {
        let mut host = SettingsHost::new(None);
        host.linked(Some("scope refused".into()));
        host.apply_snapshot(snapshot(1));
        assert_eq!(
            host.connection(),
            &Connection::ReadOnly {
                reason: "scope refused".into()
            }
        );
        host.queue(SettingsAction::SetDock {
            settings: DockSettings::default(),
        });
        assert_eq!(host.take_outbox().len(), 1, "the link refuses it visibly");
        host.linked(None);
        assert_eq!(host.connection(), &Connection::Connected);
    }

    #[test]
    fn focus_search_targets_the_scoped_text_field() {
        let i18n = Localizer::new("en-US");
        let mut host = connected();
        let mut ui = optics_ui::Ui::headless().unwrap();
        let size = (960.0, 680.0);
        let idle = optics_ui::Input::new(size, 0.016);
        host.focus_search();
        ui.frame(&idle, |f| host.render(f, size, &i18n));
        let mut typed = optics_ui::Input::new(size, 0.016);
        typed.set_text("dock");
        ui.frame(&typed, |f| host.render(f, size, &i18n));
        assert_eq!(host.search_query(), "dock");
    }

    #[test]
    fn every_page_builds_with_unique_ids_in_both_schemes_and_widths() {
        let i18n = Localizer::new("en-US");
        for scheme in [
            tessera_desktop::settings::ColorScheme::Dark,
            tessera_desktop::settings::ColorScheme::Light,
        ] {
            // Wide (labelled rail) and compact (icon rail).
            for size in [(1080.0, 760.0), (560.0, 720.0)] {
                let mut host = SettingsHost::new(None);
                let mut first = snapshot(1);
                first.preferences.color_scheme = scheme;
                host.apply_snapshot(first);
                let pages: Vec<_> = host
                    .visible_modules(&i18n)
                    .iter()
                    .map(|module| module.id)
                    .collect();
                let mut ui = optics_ui::Ui::headless().unwrap();
                for page in pages {
                    assert!(host.navigate(page.as_str()));
                    for _ in 0..2 {
                        let input = optics_ui::Input::new(size, 0.016);
                        ui.frame(&input, |f| host.render(f, size, &i18n));
                    }
                    assert!(
                        ui.stats().duplicate_count == 0,
                        "{} at {size:?} in {scheme:?} built duplicate widget ids",
                        page.as_str()
                    );
                }
            }
        }
    }

    /// An explicit module whose draft the test drives directly.
    struct FakeExplicit {
        state: std::rc::Rc<std::cell::Cell<DraftState>>,
        applied: std::rc::Rc<std::cell::Cell<u32>>,
        reverted: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl crate::module::SettingsModule for FakeExplicit {
        fn metadata(&self) -> ModuleMetadata {
            ModuleMetadata {
                id: ModuleId::new("fake"),
                title: Message::Display,
                summary: Message::DisplayDescription,
                icon: Glyph::Monitor.id(),
                tint: kit::PageTint::Blue,
                category: ModuleCategory::System,
                keywords: &[],
                apply_policy: ApplyPolicy::Explicit,
                availability: ModuleAvailability::Available,
            }
        }

        fn render(&mut self, _frame: &mut Frame, _kit: &Kit, _out: &mut ModuleEvents) {}

        fn update_settings(&mut self, _snapshot: &SettingsSnapshot) {}

        fn draft_state(&self) -> DraftState {
            self.state.get()
        }

        fn apply(&mut self, out: &mut ModuleEvents) {
            self.applied.set(self.applied.get() + 1);
            out.actions.push(SettingsAction::SetDock {
                settings: DockSettings::default(),
            });
            self.state.set(DraftState::Clean);
        }

        fn revert(&mut self) {
            self.reverted.set(self.reverted.get() + 1);
            self.state.set(DraftState::Clean);
        }
    }

    #[test]
    fn the_apply_bar_applies_and_reverts_the_selected_draft() {
        use std::cell::Cell;
        use std::rc::Rc;
        let state = Rc::new(Cell::new(DraftState::Dirty));
        let applied = Rc::new(Cell::new(0));
        let reverted = Rc::new(Cell::new(0));
        let mut modules = ModuleRegistry::default();
        modules.register(FakeExplicit {
            state: state.clone(),
            applied: applied.clone(),
            reverted: reverted.clone(),
        });
        let mut host = SettingsHost::with_modules(modules, Some("fake"));
        host.apply_snapshot(snapshot(4));

        let i18n = Localizer::new("en-US");
        let size = (1080.0, 760.0);
        let mut ui = optics_ui::Ui::headless().unwrap();
        let idle = optics_ui::Input::new(size, 0.016);
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let button = |nodes: &[A11yNode], label: Message| {
            nodes
                .iter()
                .find(|node| {
                    node.role == sys::optics_ui_role::OPTICS_UI_ROLE_BUTTON
                        && node.name == i18n.text(label)
                })
                .cloned()
        };
        let apply = button(&nodes, Message::SettingsApply).expect("a dirty draft shows the bar");
        click_at(&mut ui, &mut host, center(&apply), size, &i18n);
        assert_eq!(applied.get(), 1);
        let out = host.take_outbox();
        assert_eq!(
            out.len(),
            1,
            "the applied draft is queued with its revision"
        );
        assert_eq!(out[0].0, Some(4));

        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        assert!(
            button(&nodes, Message::SettingsApply).is_none(),
            "a clean draft hides the bar"
        );

        state.set(DraftState::Invalid(Message::InvalidPowerSettings));
        present(&mut ui, &mut host, &idle, size, &i18n);
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let apply = button(&nodes, Message::SettingsApply).expect("an invalid draft keeps the bar");
        click_at(&mut ui, &mut host, center(&apply), size, &i18n);
        assert_eq!(applied.get(), 1, "an invalid draft cannot be applied");
        let nodes = present(&mut ui, &mut host, &idle, size, &i18n);
        let revert = button(&nodes, Message::SettingsRevert).unwrap();
        click_at(&mut ui, &mut host, center(&revert), size, &i18n);
        assert_eq!(reverted.get(), 1);
    }

    #[test]
    fn search_filters_by_title_id_and_keyword() {
        let i18n = Localizer::new("en-US");
        let mut host = connected();
        host.set_search("mon");
        let ids: Vec<_> = host
            .visible_modules(&i18n)
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        assert!(ids.contains(&"display"), "{ids:?}");
        host.set_search("zzz-nothing");
        assert!(host.visible_modules(&i18n).is_empty());
        assert!(!host.activate_first_result(&i18n));
        assert!(host.clear_search());
        assert_eq!(host.visible_modules(&i18n).len(), 9);
        assert!(!host.clear_search());
    }

    #[test]
    fn enter_in_search_opens_the_first_result() {
        let i18n = Localizer::new("en-US");
        let mut host = connected();
        host.set_search("dock");
        assert!(host.activate_first_result(&i18n));
        assert_eq!(host.selected(), ModuleId::new("dock"));
    }

    #[test]
    fn a_rejection_raises_a_notice_that_navigation_clears() {
        let mut host = connected();
        host.rejected("revision conflict".into());
        assert_eq!(
            host.notice().map(|n| n.detail.as_str()),
            Some("revision conflict")
        );
        host.navigate("power");
        assert!(host.notice().is_none());
    }

    #[test]
    fn the_snapshot_drives_the_scheme_and_text_scale() {
        let mut host = SettingsHost::new(None);
        let mut light = snapshot(1);
        light.preferences.color_scheme = tessera_desktop::settings::ColorScheme::Light;
        light.preferences.text_scale = 1.25;
        host.apply_snapshot(light);
        assert!(host.design().is_light());
        assert!((host.text_scale() - 1.25).abs() < f32::EPSILON);
    }

    #[test]
    fn queued_multi_action_batch_chains_expected_revisions_sequentially() {
        let mut host = SettingsHost::new(None);
        host.apply_snapshot(snapshot(7));

        host.queue(SettingsAction::SetDesktopPreferences {
            preferences: tessera_desktop::settings::DesktopPreferences::default(),
        });
        host.queue(SettingsAction::SetWallpaper {
            settings: tessera_desktop::settings::WallpaperSettings {
                mode: "video".into(),
                source: Some("assets/wallpapers/wallpaper.mp4".into()),
            },
        });

        let outbox = host.take_outbox();
        assert_eq!(outbox.len(), 2);
        assert_eq!(outbox[0].0, Some(7));
        assert_eq!(outbox[1].0, Some(8));
        assert!(matches!(
            outbox[0].1,
            SettingsAction::SetDesktopPreferences { .. }
        ));
        assert!(matches!(outbox[1].1, SettingsAction::SetWallpaper { .. }));
    }
}
