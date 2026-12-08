use super::hover_preview::*;
use super::rendering::*;
use super::*;
use tessera_design::icons::Glyph;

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
            (Some(dragged), Some(DropSection::Transient)) if tiles[dragged].pinned => {
                let mut order: Vec<usize> = (0..n).filter(|slot| *slot != dragged).collect();
                order.insert((pinned_count - 1).min(order.len()), dragged);
                (order, pinned_count - 1)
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

    pub(super) fn reanchor_app_menu(&mut self, tiles: &[Tile], icon_rects: &[Rect]) -> bool {
        if self.app_menu.is_open() {
            if let Some((index, _)) = self
                .menu_tile
                .as_ref()
                .and_then(|key| tiles.iter().enumerate().find(|(_, tile)| &tile.key == key))
            {
                self.app_menu.set_owner(icon_rects[index]);
            } else {
                self.app_menu.dismiss();
                self.menu_tile = None;
                return true;
            }
        }
        false
    }

    pub(super) fn dismiss_expanded_autohide(&mut self) -> bool {
        let had_menu = self.app_menu.is_open();
        self.app_menu.dismiss();
        self.menu_tile = None;
        self.press = None;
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
        self.live_preview = None;
        self.hover_owner_bounds = None;
        self.hovered_preview = None;
        self.dismiss_latched = true;
        self.autohide_idle = self.autohide_timeout;
        self.anim_active = true;
        self.motion.anim_active = true;
        had_menu
    }

    #[allow(clippy::too_many_arguments)]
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
                                    let section = Self::drop_section_at(
                                        cursor_axis,
                                        n,
                                        pinned_count,
                                        axis_disp,
                                    );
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
                                _ => keep_press = false,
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
                                _ => keep_press = false,
                            }
                        }
                    }
                }
            }
            if released_edge {
                released_target = Some(press.target.clone());
                if press.dragging {
                    suppress_release_click = true;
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
                                                out.dock_reorder = Some(ids.clone());
                                                self.pending_order = Some(ids);
                                            }
                                        }
                                    }
                                    // Dropped past the divider: unpin. A still
                                    // running app reappears as a transient tile.
                                    DropSection::Transient => {
                                        let id = self.apps[ai].entry.id.clone();
                                        let ids: Vec<String> = self
                                            .apps
                                            .iter()
                                            .map(|app| app.entry.id.clone())
                                            .filter(|entry| entry != &id)
                                            .collect();
                                        self.apps.retain(|app| app.entry.id != id);
                                        out.dock_reorder = Some(ids.clone());
                                        self.pending_order = Some(ids);
                                    }
                                }
                            }
                        }
                        PressTarget::Panel => {
                            if self.position != press.start_position {
                                out.dock_position = Some(self.position);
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
                                out.dock_reorder = Some(ids.clone());
                                self.pending_order = Some(ids);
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
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_magnification_wave(
        &mut self,
        tiles: &[Tile],
        in_band: bool,
        over_hover_surface: bool,
        over_rest_bounds: bool,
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

        // When the pointer is within the hover surface (popover preview, tooltip,
        // or the air-gap bridge leading to it), lock the magnification axis to the
        // owner tile's resting centre instead of following the live cursor. This
        // keeps the originating app icon at peak magnification as a prominent
        // provenance anchor and prevents the Dock underneath from wiggling or
        // reflowing as the pointer moves across preview cards.
        let owner_centre = if over_hover_surface && !over_rest_bounds {
            self.tooltip_tile
                .as_ref()
                .or(self.hovered_tile.as_ref())
                .and_then(|key| tiles.iter().position(|t| &t.key == key))
                .map(|owner_idx| Self::rest_centre_estimate(owner_idx, n, pinned_count, axis_disp))
        } else {
            None
        };
        let magnify_axis = Self::magnification_axis(
            over_hover_surface,
            over_rest_bounds,
            owner_centre,
            cursor_axis,
        );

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
            let drifting = (state.value - target).abs() > 0.15 || state.velocity.abs() > 0.5;
            unsettled |= drifting;
        }
        if !prestepped {
            if self.was_magnific_animating && !unsettled {
                self.motion.settled_drain_frames = SETTLED_DRAIN_FRAMES;
            }
            self.was_magnific_animating = unsettled;
        }
        // An active drag keeps frames ticking: the preview follows the cursor
        // even when every spring has rested. The hover tooltip / live-preview
        // dwell and fade also tick frames so `render` never clobbers the
        // pre-pass animation state before `update_animation_state`.
        self.anim_active =
            unsettled || autohide_moving || drag_active || self.hover_surface_animating();
        self.motion.anim_active = self.anim_active;

        // The drop-preview permutation: during a tile drag the dragged tile
        // still occupies a strip slot (the bar length is unchanged), but the
        // other tiles shift aside to open the insertion gap at the preview
        // slot. The Launchpad holds slot 0. A pinned tile re-enters within
        // the pinned range; dragged past the divider it previews as the
        // first transient tile; a transient tile dragged into the pinned
        // range previews at the hovered pinned slot. `section_slot` is where
        // the transient section begins in preview order.
        eased
    }

    #[allow(clippy::too_many_arguments)]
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
        if content_progress > 0.01 {
            // The drained content fades through the optics-ui opacity switch;
            // restored after the section divider below.
            f.set_opacity(content_progress);
            for (i, t) in tiles.iter().enumerate() {
                let s = icon_rects[i].w;
                let cx = icon_rects[i].x + s * 0.5;
                let cy = icon_rects[i].y + s * 0.5;
                let rect = icon_rects[i];
                let icon_id = format!("tessera-dock-icon-{}", t.key);
                if t.launchpad {
                    // A rounded "app tile" with a 3×3 grid, so it reads as macOS's
                    // Launchpad button. The grid (real content) sizes the surface;
                    // the surface paints the rounded background behind it.
                    let bg = LayoutOpts {
                        bg: dock_colors.launchpad_tile_bg,
                        border: dock_colors.launchpad_tile_border,
                        border_width: 1.0,
                        corner_radii: optics_ui::CornerRadii::uniform(s * 0.22),
                        padding: optics_ui::Insets::all(s * 0.2),
                        cross: Align::Center,
                        ..surface_layout()
                    };
                    let gap = s * 0.1;
                    let d = (s - 2.0 * (s * 0.2) - 2.0 * gap) / 3.0;
                    // The grid is a subdivided tile: each cell is `d` logical
                    // pixels. While the Dock slides out of view its scale
                    // `s` approaches zero and `d` becomes a sub-pixel sliver.
                    // Snapping such a cell to the device grid can move its
                    // leading edge past its trailing edge, which gfx rejects
                    // as a negative rect — and a rejected encoder discards the
                    // whole chrome scene. A cell below one device pixel paints
                    // nothing visible, so do not emit it at all.
                    let cells_visible = d * self.scale >= 1.0;
                    f.place(&icon_id, &chrome_place(rect, bg), |f| {
                        if cells_visible {
                            f.column().with_opts(&grid(gap)).show(|f| {
                                for _ in 0..3 {
                                    f.row().with_opts(&grid(gap)).show(|f| {
                                        for _ in 0..3 {
                                            f.column()
                                                .with_opts(&sized_fill(
                                                    d,
                                                    d,
                                                    dock_colors.launchpad_grid,
                                                    d * 0.3,
                                                ))
                                                .show(|_| {});
                                        }
                                    });
                                }
                            });
                        }
                    });
                } else {
                    f.place(&icon_id, &chrome_place(rect, tile_opts()), |f| {
                        match t.icon.or_else(|| self.icons.default_icon()) {
                            // The pointer crosses from the binary's gfx binding type to
                            // optics-ui's ABI-identical optics_gfx_image.
                            Some(ptr) => unsafe {
                                f.image(ptr as *mut optics_ui::sys::optics_gfx_image, s, s)
                            },
                            None => f.icon(Glyph::FileText.id(), s * 0.6),
                        }
                    });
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
        f.set_opacity(1.0);

        // Preview cards keep press-edge activation (no drag gesture starts
        // on them); the per-frame pressed flag is not cleared by the host,
        // so the button-level transition was tracked at the top of render.
    }

    #[allow(clippy::too_many_arguments)]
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
        let previous_hovered_preview = self.hovered_preview;
        let preview_hit = self
            .live_preview
            .as_ref()
            .and_then(|presentation| live_preview_hit(presentation, cursor.x, cursor.y));
        self.hovered_preview = preview_hit.filter(|id| {
            self.all_windows
                .iter()
                .find(|window| window.id == *id)
                .is_some_and(|window| !window.read_only)
        });
        self.anim_active |= self.hovered_preview != previous_hovered_preview;
        let preview_action_hit = self
            .live_preview
            .as_ref()
            .and_then(|presentation| preview_card_action_hit(presentation, cursor.x, cursor.y));
        let clicked_preview = pressed_edge && !menu_was_open && self.hovered_preview.is_some();
        if clicked_preview {
            self.dock_interacted = true;
            if let Some(action) = preview_action_hit {
                match action {
                    PreviewCardAction::ToggleAlwaysOnTop(id) => {
                        if let Some(window) = self.all_windows.iter().find(|w| w.id == id)
                            && !window.read_only
                        {
                            out.window_actions.push(
                                crate::component::WindowAction::SetAlwaysOnTop(
                                    id,
                                    !window.always_on_top,
                                ),
                            );
                            out.scene_changed = true;
                        }
                    }
                    PreviewCardAction::Close(id) => {
                        out.window_actions
                            .push(crate::component::WindowAction::Close(id));
                        out.scene_changed = true;
                    }
                }
            } else {
                out.clicked = self.hovered_preview;
                self.hovered_tile = None;
                self.hover_elapsed = 0.0;
                self.tooltip_tile = None;
                self.reset_tooltip_fade();
                self.dismiss_hover_surface();
            }
        }

        // ADR-0256: Right-clicking an individual Live Preview card opens a
        // window-scoped context menu bound unambiguously to that WindowId.
        let right_clicked_preview = right_pressed
            && self.press.is_none()
            && self.hovered_preview.is_some()
            && self.live_preview.is_some();
        if right_clicked_preview
            && let Some(win_id) = self.hovered_preview
            && let Some(card) = self
                .live_preview
                .as_ref()
                .and_then(|p| p.cards.iter().find(|c| c.window == win_id))
        {
            let card_rect = to_ui_rect(card.geometry.outer);
            let label = self
                .all_windows
                .iter()
                .find(|w| w.id == win_id)
                .and_then(|w| w.title.clone().or_else(|| w.app_id.clone()))
                .unwrap_or_else(|| i18n.text(Message::UntitledWindow).to_string());
            self.dock_interacted = true;
            self.app_menu.open(label, None, [win_id], card_rect, None);
            self.menu_tile = None;
            out.scene_changed = true;
        }

        // Arm the press lifecycle: a pinned-app tile press may become a
        // reorder drag; a press on empty panel space may become an edge
        // drag. Anything else stays a pending click.
        if pressed_edge && !menu_was_open && !clicked_preview && self.press.is_none() {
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
                    out.toggle_pivot = true;
                } else if let Some(id) = t.focus {
                    out.clicked = Some(id);
                } else if let Some(ai) = t.spawn {
                    out.activate_entry(self.apps[ai].entry.clone());
                }
            }
        }

        if right_pressed
            && !right_clicked_preview
            && self.press.is_none()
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
                self.app_menu.open(
                    tile.label.clone(),
                    tile.app.map(|app| self.apps[app].entry.clone()),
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

        // Reveal an app name or running-window previews after a short dwell.
        // Once open, the popover retains its owner while the pointer crosses
        // the gap above the Dock and enters a preview card.
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update_hover_surfaces(
        &mut self,
        f: &mut Frame,
        tiles: &[Tile],
        icon_rects: &[Rect],
        hit: Option<usize>,
        over_hover_surface: bool,
        cursor: (f32, f32),
        disp: (f32, f32),
        position: DockPosition,
        dt: f32,
    ) {
        let cursor = Point2D {
            x: cursor.0,
            y: cursor.1,
        };
        let disp = Point2D {
            x: disp.0,
            y: disp.1,
        };
        // ADR-0256: While a Live Preview is open and the pointer is inside its
        // Safe Corridor or aiming toward it (Safe Triangle), freeze `hovered_tile`
        // so diagonal transit across adjacent tiles never swaps or destroys it.
        let aiming_at_preview = self.pointer_aiming_at_preview((cursor.x, cursor.y));
        let hold_preview_owner = self.live_preview.is_some()
            && self.tooltip_tile.is_some()
            && (over_hover_surface || aiming_at_preview);

        let raw_hovered_tile = if hold_preview_owner {
            self.preview_exit_grace = 0.0;
            self.tooltip_tile.clone()
        } else {
            hit.map(|i| tiles[i].key.clone()).or_else(|| {
                over_hover_surface
                    .then(|| self.tooltip_tile.clone())
                    .flatten()
            })
        };

        // Brief exit grace window when pointer briefly skims outside an active
        // Live Preview (not onto another tile): keeps the preview steady.
        let hovered_tile = if raw_hovered_tile.is_none()
            && self.live_preview.is_some()
            && self.tooltip_tile.is_some()
        {
            self.preview_exit_grace += dt;
            if self.preview_exit_grace < PREVIEW_EXIT_GRACE_SECS {
                self.tooltip_tile.clone()
            } else {
                self.preview_exit_grace = 0.0;
                None
            }
        } else {
            self.preview_exit_grace = 0.0;
            raw_hovered_tile
        };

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
            self.live_preview = None;
            self.hover_owner_bounds = None;
            self.hovered_preview = None;
        }
        // The bubble's dwell and fade are advanced in `prepare_frame`, before
        // the damage assessment runs (ADR-0217). Advancing them here could not
        // work: `prepare_frame` recomputes `anim_active` on the next frame
        // before anything reads it, so an `|=` written in `render` is
        // unreachable, and the timer gating the bubble never advanced when
        // nothing else was moving.

        if let Some((index, tile)) = self
            .tooltip_tile
            .as_ref()
            .and_then(|key| tiles.iter().enumerate().find(|(_, tile)| &tile.key == key))
        {
            // Once the popover exists, freeze its owner geometry. The Dock's
            // magnification spring can keep settling underneath it, but the
            // compositor preview, glass body, labels, and pointer bridge must
            // remain on one exact rectangle instead of chasing that spring a
            // frame apart.
            let owner = self.hover_owner_bounds.unwrap_or(icon_rects[index]);
            self.hover_owner_bounds = Some(owner);
            let side = Self::popup_side_for(position);
            if tile.windows.is_empty() {
                let rect = tooltip_rect(
                    f,
                    &self.design,
                    &tile.label,
                    owner,
                    (disp.x, disp.y),
                    self.tooltip_alpha(),
                    side,
                );
                self.hover_surface_bounds = Some(rect);
                Self::record_hover_surface_damage(
                    &mut self.hover_damage_rect,
                    &mut self.hover_drain_frames,
                    rect,
                );
                self.live_preview = None;
                self.hovered_preview = None;
                render_tooltip(f, &self.design, &tile.label, rect, self.tooltip_alpha());
            } else {
                let mut presentation = live_preview_layout(
                    &self.design,
                    (disp.x, disp.y),
                    owner,
                    &tile.windows,
                    self.tooltip_alpha(),
                    position,
                );
                let panel_rect = to_ui_rect(presentation.panel);
                self.hover_surface_bounds = Some(panel_rect);
                Self::record_hover_surface_damage(
                    &mut self.hover_damage_rect,
                    &mut self.hover_drain_frames,
                    panel_rect,
                );
                let previous_hovered_preview = self.hovered_preview;
                self.hovered_preview =
                    live_preview_hit(&presentation, cursor.x, cursor.y).filter(|id| {
                        self.all_windows
                            .iter()
                            .find(|window| window.id == *id)
                            .is_some_and(|window| !window.read_only)
                    });
                self.anim_active |= self.hovered_preview != previous_hovered_preview;
                presentation.focused = self.hovered_preview;
                render_live_preview_chrome(
                    f,
                    &self.design,
                    &presentation,
                    &self.all_windows,
                    self.hovered_preview,
                );
                self.live_preview = Some(presentation);
            }
        } else {
            if let Some(bounds) = self.hover_surface_bounds.take() {
                Self::record_hover_surface_damage(
                    &mut self.hover_damage_rect,
                    &mut self.hover_drain_frames,
                    bounds,
                );
            }
            self.live_preview = None;
            self.hover_owner_bounds = None;
            self.hovered_preview = None;
            if self.hover_drain_frames > 0 {
                self.hover_drain_frames -= 1;
                if self.hover_drain_frames == 0 {
                    self.hover_damage_rect = None;
                }
            }
        }
        // `update_hover_surfaces` is the authoritative pass that resolves
        // `self.hovered_tile` against the painted tile geometry; fold
        // `hover_surface_animating()` here so `Runtime::update_animation_state`
        // (called at the end of `render_and_present`) sees `anim_pending() == true`
        // on the very frame the pointer lands on a tile or while the bubble fades.
        self.anim_active |= self.hover_surface_animating();
    }
}
