use super::hover_preview::*;
use super::rendering::*;
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Point2D {
    pub(super) x: f32,
    pub(super) y: f32,
}

pub(super) struct DragOutcome {
    pub(super) suppress_release_click: bool,
    pub(super) released_target: Option<PressTarget>,
    pub(super) drag_strip: Option<usize>,
    pub(super) drag_insert: Option<usize>,
    pub(super) drag_section: Option<DropSection>,
    pub(super) apps_changed: bool,
    pub(super) drag_ended: bool,
}

impl Dock {
    pub(super) fn drop_preview_permutation(
        drag_strip: Option<usize>,
        drag_section: Option<DropSection>,
        drag_insert: Option<usize>,
        n: usize,
        pinned_count: usize,
        tiles: &[Tile],
    ) -> (Vec<usize>, usize) {
        match (drag_strip, drag_section) {
            (Some(dragged), Some(DropSection::Remove)) if tiles[dragged].pinned => {
                // Close the vacated slot in the Dock bar while the icon is
                // pulled away into the macOS "Remove" tear-off zone.
                let order: Vec<usize> = (0..n).filter(|slot| *slot != dragged).collect();
                (order, pinned_count.saturating_sub(1))
            }
            (Some(dragged), Some(DropSection::Pinned)) => {
                let insert = drag_insert.unwrap_or(0);
                let mut order: Vec<usize> = (0..n).filter(|slot| *slot != dragged).collect();
                order.insert((insert + 1).min(order.len()), dragged);
                let section_slot = if tiles[dragged].pinned {
                    pinned_count
                } else {
                    pinned_count + 1
                };
                (order, section_slot)
            }
            _ => ((0..n).collect(), pinned_count),
        }
    }

    pub(super) fn reanchor_app_menu(
        &mut self,
        tiles: &[Tile],
        icon_rects: &[Rect],
        disp: (f32, f32),
    ) -> bool {
        if self.app_menu.is_open() {
            if let Some((index, _)) = self
                .menu_tile
                .as_ref()
                .and_then(|key| tiles.iter().enumerate().find(|(_, tile)| &tile.key == key))
            {
                self.app_menu.set_owner(icon_rects[index]);
            } else {
                if let Some(envelope) = self.app_menu.damage_bounds(disp) {
                    Self::record_menu_damage(&mut self.menu_damage_rect, envelope);
                }
                self.menu_retire_frames = 5;
                self.app_menu.dismiss();
                self.menu_tile = None;
                self.menu_last_envelope = None;
                return true;
            }
        }
        false
    }

    pub(super) fn dismiss_expanded_autohide(&mut self, disp: (f32, f32)) -> bool {
        let had_menu = self.app_menu.is_open();
        if had_menu {
            if let Some(envelope) = self.app_menu.damage_bounds(disp) {
                Self::record_menu_damage(&mut self.menu_damage_rect, envelope);
            }
            self.menu_retire_frames = 5;
        }
        if self.press.as_ref().is_some_and(|p| p.dragging) {
            self.drag_retire_frames = 5;
        }
        self.app_menu.dismiss();
        self.menu_tile = None;
        self.menu_last_envelope = None;
        self.press = None;
        self.drag_remove_progress = 0.0;
        self.hovered_tile = None;
        self.hover_elapsed = 0.0;
        self.tooltip_tile = None;
        self.reset_tooltip_fade();
        if let Some(bounds) = self.hover_surface_bounds.take() {
            Self::record_hover_surface_damage(
                &mut self.hover_damage_rect,
                &mut self.hover_drain_frames,
                bounds,
            );
        }
        self.dismiss_latched = true;
        self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
        self.anim_active = true;
        self.motion.anim_active = true;
        had_menu
    }

    pub(super) fn handle_press_and_drag(
        &mut self,
        tiles: &[Tile],
        down: bool,
        released_edge: bool,
        cursor: (f32, f32),
        disp: (f32, f32),
        axis_disp: f32,
        cursor_axis: f32,
        n: usize,
        pinned_count: usize,
        out: &mut ChromeEvents,
    ) -> DragOutcome {
        let cursor = Point2D {
            x: cursor.0,
            y: cursor.1,
        };
        let disp = Point2D {
            x: disp.0,
            y: disp.1,
        };
        let mut suppress_release_click = false;
        let mut released_target: Option<PressTarget> = None;
        let mut drag_strip: Option<usize> = None;
        let mut drag_insert: Option<usize> = None;
        let mut drag_section: Option<DropSection> = None;
        let mut apps_changed = false;
        let mut drag_ended = false;

        if let Some(mut press) = self.press.take() {
            let mut keep_press = true;
            if down {
                if !press.dragging
                    && Self::drag_threshold_exceeded(press.origin, (cursor.x, cursor.y))
                {
                    press.dragging = match &press.target {
                        PressTarget::PinnedTile(key) => tiles
                            .iter()
                            .any(|tile| &tile.key == key && tile.pinned && tile.app.is_some()),
                        PressTarget::Panel => true,
                        // A transient tile that resolves to a desktop entry
                        // drags across the section divider to pin.
                        PressTarget::OtherTile(key) => tiles.iter().any(|tile| {
                            &tile.key == key && !tile.pinned && tile.pin_entry.is_some()
                        }),
                    };
                }
                if press.dragging {
                    self.dock_interacted = true;
                    self.anim_active = true;
                    match &press.target {
                        PressTarget::PinnedTile(key) => {
                            let strip = tiles.iter().position(|tile| &tile.key == key);
                            match strip {
                                Some(strip)
                                    if tiles[strip].pinned && tiles[strip].app.is_some() =>
                                {
                                    drag_strip = Some(strip);
                                    let rest_bounds = Self::rest_bounds(
                                        n,
                                        pinned_count,
                                        self.position,
                                        (disp.x, disp.y),
                                    );
                                    let removing = DockState::drag_away_to_remove(
                                        self.position,
                                        (cursor.x, cursor.y),
                                        rest_bounds,
                                        (disp.x, disp.y),
                                        press.section == DropSection::Remove,
                                    );
                                    // Within tear-off distance of the Dock a pinned tile always
                                    // reorders cleanly in the pinned strip (never silently
                                    // unpins without showing the translucent "Remove" feedback).
                                    let section = if removing {
                                        DropSection::Remove
                                    } else {
                                        DropSection::Pinned
                                    };
                                    press.section = section;
                                    drag_section = Some(section);
                                    if section == DropSection::Pinned {
                                        // The insertion slot over the pinned-app
                                        // rest centres, the dragged tile excluded.
                                        let pinned_centres: Vec<f32> = (1..pinned_count)
                                            .filter(|slot| *slot != strip)
                                            .map(|slot| {
                                                Self::rest_centre_estimate(
                                                    slot,
                                                    n,
                                                    pinned_count,
                                                    axis_disp,
                                                )
                                            })
                                            .collect();
                                        let insert =
                                            Self::drop_insert_index(&pinned_centres, cursor_axis);
                                        press.insert = Some(insert);
                                        drag_insert = Some(insert);
                                    } else {
                                        press.insert = None;
                                    }
                                }
                                // The dragged tile vanished mid-gesture (a
                                // window or catalog change): cancel the press.
                                _ => {
                                    keep_press = false;
                                    drag_ended = true;
                                    self.drag_retire_frames = 5;
                                }
                            }
                        }
                        PressTarget::Panel => {
                            if let Some(target) =
                                Self::edge_drag_target((cursor.x, cursor.y), (disp.x, disp.y))
                                && target != self.position
                            {
                                self.position = target;
                                self.app_menu.set_side(Self::popup_side_for(target));
                                self.anim_active = true;
                            }
                        }
                        PressTarget::OtherTile(key) => {
                            let strip = tiles.iter().position(|tile| &tile.key == key);
                            match strip {
                                Some(strip)
                                    if !tiles[strip].pinned && tiles[strip].pin_entry.is_some() =>
                                {
                                    drag_strip = Some(strip);
                                    let section = Self::drop_section_at(
                                        cursor_axis,
                                        n,
                                        pinned_count,
                                        axis_disp,
                                    );
                                    press.section = section;
                                    drag_section = Some(section);
                                    if section == DropSection::Pinned {
                                        let pinned_centres: Vec<f32> = (1..pinned_count)
                                            .map(|slot| {
                                                Self::rest_centre_estimate(
                                                    slot,
                                                    n,
                                                    pinned_count,
                                                    axis_disp,
                                                )
                                            })
                                            .collect();
                                        let insert =
                                            Self::drop_insert_index(&pinned_centres, cursor_axis);
                                        press.insert = Some(insert);
                                        drag_insert = Some(insert);
                                    } else {
                                        press.insert = None;
                                    }
                                }
                                _ => {
                                    keep_press = false;
                                    drag_ended = true;
                                    self.drag_retire_frames = 5;
                                }
                            }
                        }
                    }
                }
            }
            if released_edge {
                released_target = Some(press.target.clone());
                if press.dragging {
                    suppress_release_click = true;
                    drag_ended = true;
                    self.drag_retire_frames = 5;
                    match &press.target {
                        PressTarget::PinnedTile(key) => {
                            let strip = tiles.iter().position(|tile| &tile.key == key);
                            if let Some(strip) = strip
                                && strip >= 1
                                && tiles[strip].pinned
                                && let Some(ai) = tiles[strip].app
                            {
                                match press.section {
                                    DropSection::Pinned => {
                                        if let Some(insert) = press.insert {
                                            let mut ids: Vec<String> = self
                                                .apps
                                                .iter()
                                                .map(|app| app.entry.id.clone())
                                                .collect();
                                            // Strip index 0 is the Launchpad; the
                                            // pinned apps sequence starts at 1.
                                            if Self::move_element(&mut ids, strip - 1, insert) {
                                                self.pending_reorder = Some(ids.clone());
                                                self.pending_order = Some(ids);
                                                out.scene_changed = true;
                                                apps_changed = true;
                                            }
                                        }
                                    }
                                    // Pulled away from the Dock into the macOS "Remove"
                                    // zone: unpin. A still running app reappears as a
                                    // transient tile.
                                    DropSection::Transient | DropSection::Remove => {
                                        let id = self.apps[ai].entry.id.clone();
                                        let ids: Vec<String> = self
                                            .apps
                                            .iter()
                                            .map(|app| app.entry.id.clone())
                                            .filter(|entry| entry != &id)
                                            .collect();
                                        self.apps.retain(|app| app.entry.id != id);
                                        self.catalog_revision =
                                            self.catalog_revision.wrapping_add(1);
                                        self.pending_reorder = Some(ids.clone());
                                        self.pending_order = Some(ids);
                                        out.scene_changed = true;
                                        apps_changed = true;
                                    }
                                }
                            }
                        }
                        PressTarget::Panel => {
                            if self.position != press.start_position {
                                self.pending_position = Some(self.position);
                            }
                        }
                        PressTarget::OtherTile(key) => {
                            let strip = tiles.iter().position(|tile| &tile.key == key);
                            // Dropped into the pinned strip: pin at the
                            // previewed slot.
                            if let Some(strip) = strip
                                && !tiles[strip].pinned
                                && press.section == DropSection::Pinned
                                && let (Some(insert), Some(entry_id)) =
                                    (press.insert, tiles[strip].pin_entry.clone())
                                && let Some(entry) = self
                                    .all_apps
                                    .iter()
                                    .find(|entry| entry.id == entry_id)
                                    .cloned()
                            {
                                let pos = insert.min(self.apps.len());
                                let mut ids: Vec<String> =
                                    self.apps.iter().map(|app| app.entry.id.clone()).collect();
                                ids.insert(pos, entry_id);
                                self.apps.insert(
                                    pos,
                                    DockApp {
                                        keys: entry.match_keys(),
                                        entry,
                                    },
                                );
                                self.catalog_revision = self.catalog_revision.wrapping_add(1);
                                self.pending_reorder = Some(ids.clone());
                                self.pending_order = Some(ids);
                                out.scene_changed = true;
                                apps_changed = true;
                            }
                        }
                    }
                }
            } else if keep_press {
                self.press = Some(press);
            }
        }

        DragOutcome {
            suppress_release_click,
            released_target,
            drag_strip,
            drag_insert,
            drag_section,
            apps_changed,
            drag_ended,
        }
    }

    pub(super) fn step_magnification_wave(
        &mut self,
        tiles: &[Tile],
        in_band: bool,
        cursor_axis: f32,
        axis_disp: f32,
        n: usize,
        pinned_count: usize,
        dt: f32,
        menu_was_open: bool,
        autohide_moving: bool,
        drag_active: bool,
    ) -> Vec<f32> {
        let mut eased: Vec<f32> = Vec::with_capacity(n);
        // Track per-tile (target, velocity) so the anim-pending check below can
        // tell when every spring has fully rested.
        let mut unsettled = false;
        let magnify_axis = cursor_axis;

        let prestepped = self.sizes_stepped_in_prepass;
        self.sizes_stepped_in_prepass = false;

        for (i, t) in tiles.iter().enumerate() {
            let target = Self::magnification_target(
                in_band,
                magnify_axis,
                Self::rest_centre_estimate(i, n, pinned_count, axis_disp),
            );
            let mut newly_inserted = false;
            // Look up before inserting so an existing tile does not pay a
            // key clone every frame.
            let state = match self.sizes.get_mut(&t.key) {
                Some(state) => state,
                None => {
                    newly_inserted = true;
                    self.sizes.entry(t.key.clone()).or_insert(SpringState {
                        value: if menu_was_open {
                            DOCK_TILE
                        } else {
                            DOCK_TILE_BIRTH
                        },
                        velocity: 0.0,
                    })
                }
            };
            // A context menu must not become a moving target. Freeze the
            // complete wave exactly where it was opened; once the menu closes,
            // the same springs resume toward the live pointer targets.
            if menu_was_open {
                state.velocity = 0.0;
                eased.push(state.value);
                continue;
            }
            if !prestepped || newly_inserted {
                eased.push(Self::spring(state, target, dt, self.reduced_motion));
            } else {
                eased.push(state.value);
            }
            // A spring is still animating while it is meaningfully off its
            // target or still moving. Sub-pixel drift is ignored so we don't
            // tick forever chasing float noise.
            let drifting = !tessera_design::motion::MAGNIFY.settled(state, target);
            unsettled |= drifting;
        }
        if !prestepped {
            if self.was_magnific_animating && !unsettled {
                self.motion.settled_this_frame = true;
            }
            self.was_magnific_animating = unsettled;
        }
        // An active drag keeps frames ticking: the floating dragged icon
        // follows the cursor even when every spring has rested. The hover
        // callout dwell and fade also tick frames so `render` never clobbers
        // the pre-pass animation state before `update_animation_state`.
        self.anim_active =
            unsettled || autohide_moving || drag_active || self.hover_surface_animating();
        self.motion.anim_active = self.anim_active;

        // The drop-preview permutation: during a reorder drag the dragged tile
        // opens an insertion gap at the preview slot; pulled away into the
        // macOS "Remove" zone its vacated slot closes in the bar.
        eased
    }

    pub(super) fn render_strip_content(
        &self,
        f: &mut Frame,
        tiles: &[Tile],
        icon_rects: &[Rect],
        drag_strip: Option<usize>,
        position: DockPosition,
        icon_baseline: f32,
        content_progress: f32,
        panel_rect: Rect,
        order: &[usize],
        section_slot: usize,
        live_section_gap: f32,
        _axis_disp: f32,
        eased: &[f32],
        centres: &[f32],
    ) {
        let centre = |i: usize| centres[i];
        let dock_colors = self.design.dock;
        let f = &mut *tessera_design::materials::fade(f, content_progress);
        if content_progress > 0.01 {
            // Paint stationary strip icons first, then the floating dragged tile
            // last so it always renders above the bar and neighbouring icons.

            let paint_tile = |f: &mut Frame, i: usize, t: &Tile, opacity: f32| {
                let s = icon_rects[i].w;
                let cx = icon_rects[i].x + s * 0.5;
                let cy = icon_rects[i].y + s * 0.5;
                let rect = icon_rects[i];
                let icon = if t.launchpad {
                    let key = if self.design.is_light() {
                        tessera_shell::component::LAUNCHER_ICON_LIGHT_KEY
                    } else {
                        tessera_shell::component::LAUNCHER_ICON_DARK_KEY
                    };
                    self.icons.get(key)
                } else {
                    t.icon.or_else(|| self.icons.default_icon())
                };
                {
                    let f = &mut *tessera_design::materials::fade(f, opacity);
                    let icon_id = format!("tessera-dock-icon-{}", t.key);
                    if let Some(ptr) = icon {
                        f.place(&icon_id, &chrome_place(rect, tile_opts()), |f| {
                            // The pointer crosses from the binary's gfx binding type to
                            // optics-ui's ABI-identical optics_gfx_image.
                            unsafe { f.image(ptr as *mut optics_ui::sys::optics_gfx_image, s, s) }
                        });
                    } else {
                        // Vector squircle fallback when no GPU icon texture is bound
                        // (e.g., headless CPU previews or before an async icon upload).
                        let palette = tessera_design::SettingsColors::for_design(&self.design);
                        let (bg, fg) = if t.launchpad {
                            (
                                self.design.dial_colors().selection_surface,
                                self.design.colors.menu_text,
                            )
                        } else {
                            let hash = t.key.bytes().fold(0usize, |acc, b| {
                                acc.wrapping_mul(31).wrapping_add(b as usize)
                            });
                            let tints = [
                                tessera_design::PageTint::Blue,
                                tessera_design::PageTint::Indigo,
                                tessera_design::PageTint::Purple,
                                tessera_design::PageTint::Pink,
                                tessera_design::PageTint::Orange,
                                tessera_design::PageTint::Green,
                                tessera_design::PageTint::Teal,
                            ];
                            (palette.tint(tints[hash % tints.len()]), palette.on_tint)
                        };
                        let opts = LayoutOpts {
                            bg,
                            corner_radii: optics_ui::CornerRadii::uniform(s * 0.24),
                            padding: optics_ui::Insets::ZERO,
                            ..tessera_design::materials::surface_layout()
                        };
                        f.place(&icon_id, &chrome_place(rect, opts), |f| {
                            let orig = f.theme();
                            f.set_theme(orig.with_fg(fg));
                            f.centered(s, s, |f| {
                                if t.launchpad {
                                    f.icon(tessera_design::icons::Glyph::Grid.id(), s * 0.48);
                                } else if let Some(ch) = t.label.chars().next() {
                                    f.label_with(
                                        &ch.to_uppercase().to_string(),
                                        &optics_ui::LabelOpts {
                                            size: (s * 0.44).max(12.0),
                                            weight: 600.0,
                                            ..Default::default()
                                        },
                                    );
                                }
                            });
                            f.set_theme(orig);
                        });
                    }
                }

                if t.running && Some(i) != drag_strip {
                    // Centre the dot in the flat strip between the icon
                    // baseline and the panel's near edge, so it never falls
                    // into the rounded corner region (and outside the bar)
                    // on the first or last tile. On a side dock the strip —
                    // and the stadium's long axis — is vertical.
                    let dot_long = (if t.windows.len() > 1 {
                        DOCK_DOT_STADIUM
                    } else {
                        DOCK_DOT
                    } * content_progress)
                        .max(0.0);
                    let dot_thick = (DOCK_DOT * content_progress).max(0.0);
                    let strip_span =
                        (DOCK_BASELINE_INSET.max(DOCK_DOT) * content_progress).max(0.0);
                    let dot_rect = match position {
                        DockPosition::Top => Rect {
                            x: cx - dot_long * 0.5,
                            y: icon_baseline - strip_span + (strip_span - dot_thick) * 0.5,
                            w: dot_long,
                            h: dot_thick,
                        },
                        DockPosition::Bottom => Rect {
                            x: cx - dot_long * 0.5,
                            y: icon_baseline + (strip_span - dot_thick) * 0.5,
                            w: dot_long,
                            h: dot_thick,
                        },
                        DockPosition::Left => Rect {
                            x: icon_baseline - strip_span + (strip_span - dot_thick) * 0.5,
                            y: cy - dot_long * 0.5,
                            w: dot_thick,
                            h: dot_long,
                        },
                        DockPosition::Right => Rect {
                            x: icon_baseline + (strip_span - dot_thick) * 0.5,
                            y: cy - dot_long * 0.5,
                            w: dot_thick,
                            h: dot_long,
                        },
                    };
                    let color = if t.activated {
                        dock_colors.running_dot_active
                    } else {
                        dock_colors.running_dot_inactive
                    };
                    let dot_id = format!("tessera-dock-dot-{}", t.key);
                    f.place(&dot_id, &chrome_place(dot_rect, tile_opts()), |f| {
                        f.column()
                            .with_opts(&sized_fill(dot_rect.w, dot_rect.h, color, dot_thick * 0.5))
                            .show(|_| {});
                    });
                }
            };
            for (i, t) in tiles.iter().enumerate() {
                if Some(i) == drag_strip {
                    continue;
                }
                paint_tile(f, i, t, 1.0);
            }
            if let Some(dragged) = drag_strip
                && let Some(t) = tiles.get(dragged)
            {
                let fade = 1.0 - (1.0 - DRAG_REMOVE_ICON_OPACITY) * self.drag_remove_progress;
                paint_tile(f, dragged, t, fade);
            }
        }

        // A slim divider in the section gap separates the kept strip from
        // the transient running apps, like macOS's Dock. On a side dock the
        // divider lies across the strip: a horizontal hairline. The boundary
        // follows the live preview order, so the divider itself takes part in
        // the reflow when a drag crosses it.
        if live_section_gap > 0.0 && content_progress > 0.01 {
            let before = order[section_slot - 1];
            let after = order[section_slot];
            let divider_axis =
                (centre(before) + eased[before] * 0.5 + centre(after) - eased[after] * 0.5) * 0.5;
            let (divider_center, divider_thick) = snapped_hairline(divider_axis, self.scale);
            let divider_len = (DOCK_TILE * 0.55).max(0.0);
            let divider_rect = match position {
                DockPosition::Top | DockPosition::Bottom => Rect {
                    x: divider_center - divider_thick * 0.5,
                    y: panel_rect.y + (panel_rect.h - divider_len) * 0.5,
                    w: divider_thick,
                    h: divider_len,
                },
                DockPosition::Left | DockPosition::Right => Rect {
                    x: panel_rect.x + (panel_rect.w - divider_len) * 0.5,
                    y: divider_center - divider_thick * 0.5,
                    w: divider_len,
                    h: divider_thick,
                },
            };
            f.place(
                "tessera-dock-section-divider",
                &chrome_place(divider_rect, surface_layout()),
                |f| {
                    f.column()
                        .with_opts(&sized_fill(
                            divider_rect.w,
                            divider_rect.h,
                            dock_colors.section_divider,
                            // Deliberately sharp: the divider is a hairline,
                            // and any radius at or below 0.5 falls back to the
                            // same sharp rect path in optics-ui anyway.
                            0.0,
                        ))
                        .show(|_| {});
                },
            );
        }
    }

    pub(super) fn handle_pointer_interactions(
        &mut self,
        tiles: &[Tile],
        icon_rects: &[Rect],
        panel_rect: Rect,
        hit: Option<usize>,
        pressed_edge: bool,
        released_edge: bool,
        right_pressed: bool,
        suppress_release_click: bool,
        released_target: Option<PressTarget>,
        cursor: (f32, f32),
        over_rest_bounds: bool,
        content_progress: f32,
        menu_was_open: bool,
        position: DockPosition,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let cursor = Point2D {
            x: cursor.0,
            y: cursor.1,
        };

        // Arm the press lifecycle: a pinned-app tile press may become a
        // reorder drag; a press on empty panel space may become an edge
        // drag. Anything else stays a pending click.
        if pressed_edge && !menu_was_open && self.press.is_none() {
            if let Some(i) = hit {
                let tile = &tiles[i];
                let target = if tile.pinned && tile.app.is_some() {
                    PressTarget::PinnedTile(tile.key.clone())
                } else {
                    PressTarget::OtherTile(tile.key.clone())
                };
                let section = if tile.pinned {
                    DropSection::Pinned
                } else {
                    DropSection::Transient
                };
                self.press = Some(PressState {
                    origin: (cursor.x, cursor.y),
                    target,
                    dragging: false,
                    section,
                    insert: None,
                    start_position: position,
                });
            } else if over_rest_bounds
                && content_progress > 0.01
                && cursor.x >= panel_rect.x
                && cursor.y >= panel_rect.y
                && cursor.x < panel_rect.x + panel_rect.w
                && cursor.y < panel_rect.y + panel_rect.h
            {
                self.press = Some(PressState {
                    origin: (cursor.x, cursor.y),
                    target: PressTarget::Panel,
                    dragging: false,
                    section: DropSection::Pinned,
                    insert: None,
                    start_position: position,
                });
            }
        }

        // A click fires on the release edge, and only when the press began
        // on the same tile and never became a drag.
        if released_edge
            && !suppress_release_click
            && !menu_was_open
            && let (Some(target), Some(i)) = (released_target, hit)
        {
            let pressed_this_tile = match &target {
                PressTarget::PinnedTile(key) | PressTarget::OtherTile(key) => key == &tiles[i].key,
                PressTarget::Panel => false,
            };
            if pressed_this_tile {
                self.dock_interacted = true;
                let t = &tiles[i];
                if t.launchpad {
                    self.pending_toggle_pivot = true;
                } else if let Some(id) = t.focus {
                    out.clicked = Some(id);
                } else if let Some(ai) = t.spawn {
                    out.activate_entry(self.apps[ai].entry.clone());
                }
            }
        }

        if right_pressed
            && self.press.is_none()
            && !self
                .last_display
                .is_some_and(|disp| self.app_menu.contains(cursor.x, cursor.y, disp))
            && let Some(i) = hit
        {
            self.dock_interacted = true;
            let tile = &tiles[i];
            if !tile.launchpad {
                let pin_action = if let Some(ai) = tile.app {
                    // A pinned tile always offers removal from the strip.
                    Some(PinAction::Unpin(self.apps[ai].entry.id.clone()))
                } else {
                    // A transient tile offers "Keep in Dock" when its app
                    // resolved to an enumerated desktop entry at build time.
                    tile.pin_entry.clone().map(PinAction::Pin)
                };
                let entry = tile
                    .app
                    .map(|app| self.apps[app].entry.clone())
                    .or_else(|| {
                        tile.pin_entry
                            .as_deref()
                            .and_then(|id| self.all_apps.iter().find(|e| e.id == id).cloned())
                    });
                self.app_menu.open(
                    tile.label.clone(),
                    entry,
                    tile.windows.iter().copied(),
                    icon_rects[i],
                    pin_action,
                );
                self.menu_tile = Some(tile.key.clone());
                // A popup is a structural change with no animation and no
                // host-owned snapshot to carry it: without this the menu opens
                // into the model but never into a rebuilt scene.
                out.scene_changed = true;
            }
        }

        let _ = i18n;
    }

    pub(super) fn update_hover_surfaces(
        &mut self,
        f: &mut Frame,
        tiles: &[Tile],
        icon_rects: &[Rect],
        hit: Option<usize>,
        disp: (f32, f32),
        position: DockPosition,
    ) {
        let disp = Point2D {
            x: disp.0,
            y: disp.1,
        };
        let hovered_tile = hit.map(|i| tiles[i].key.clone());

        if self.hovered_tile != hovered_tile {
            self.hovered_tile = hovered_tile;
            self.hover_elapsed = 0.0;
            self.tooltip_tile = None;
            self.reset_tooltip_fade();
            self.dismiss_hover_surface();
        }

        if self.app_menu.is_open() {
            self.tooltip_tile = None;
            self.reset_tooltip_fade();
            if let Some(bounds) = self.hover_surface_bounds.take() {
                Self::record_hover_surface_damage(
                    &mut self.hover_damage_rect,
                    &mut self.hover_drain_frames,
                    bounds,
                );
            }
        }

        if let Some((index, tile)) = self
            .tooltip_tile
            .as_ref()
            .and_then(|key| tiles.iter().enumerate().find(|(_, tile)| &tile.key == key))
        {
            let owner = icon_rects[index];
            let side = Self::popup_side_for(position);
            let layout =
                tooltip_layout(f, &self.design, &tile.label, owner, (disp.x, disp.y), side);
            let damage = render_tooltip(
                f,
                "tessera-dock-app-name",
                &self.design,
                &tile.label,
                layout,
                self.tooltip_alpha(),
            );
            self.hover_surface_bounds = Some(layout.outer);
            Self::record_hover_surface_damage(
                &mut self.hover_damage_rect,
                &mut self.hover_drain_frames,
                damage,
            );
        } else {
            if let Some(bounds) = self.hover_surface_bounds.take() {
                Self::record_hover_surface_damage(
                    &mut self.hover_damage_rect,
                    &mut self.hover_drain_frames,
                    bounds,
                );
            }
            if self.hover_drain_frames > 0 {
                self.hover_drain_frames -= 1;
                if self.hover_drain_frames == 0 {
                    self.hover_damage_rect = None;
                }
            }
        }
        self.anim_active |= self.hover_surface_animating();
    }
}
