pub(crate) use super::motion::detect_cursor_retreat;
use super::*;

impl Chrome for Dock {
    fn render(
        &mut self,
        f: &mut Frame,
        input: &Input,
        windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let disp = input.as_raw().display_size;
        let dt = input.as_raw().dt_seconds.max(0.0);
        let cursor = input.as_raw().cursor;
        let down = input.as_raw().mouse_down.first().copied().unwrap_or(false);
        self.last_display = Some((disp.x, disp.y));

        // A fullscreen client owns the whole output edge: no animation,
        // hover target, popup, or residual tooltip may surface above it.
        if self.fullscreen_locked() {
            self.dismiss_transient_ui();
            self.menu_retire_frames = 0;
            self.menu_damage_rect = None;
            self.menu_last_envelope = None;
            self.drag_retire_frames = 0;
            self.motion.reveal = SpringState::new(0.0);
            self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
            self.anim_active = false;
            self.prev_down = down;
            return;
        }

        self.apply_pending_order();

        let dock_obscured = self.obscured_by_windows(windows, (disp.x, disp.y));
        self.set_dock_obscured(dock_obscured);

        if !self.autohide_stepped_in_prepass {
            let drag_active = self.press.as_ref().is_some_and(|press| press.dragging);
            self.step_autohide_motion(dt, (cursor.x, cursor.y), (disp.x, disp.y), drag_active);
        }
        self.autohide_stepped_in_prepass = false;

        // When autohidden and completely slid out (reveal <= 0.001), the Dock
        // draws zero pixels; its bound Hot Zone handles summoning (ADR-0254).
        if self.effective_autohide() && self.autohide_reveal() <= 0.001 {
            self.dismiss_transient_ui();
            self.motion.anim_active = self.anim_active;
            self.prev_down = down;
            return;
        }

        let menu_was_open = self.app_menu.is_open();

        // The Launchpad tile always leads the strip (macOS-style), followed by
        // the pinned apps and any unpinned running windows. The strip is
        // workspace-global: it is built from the retained `all_windows`
        // snapshot, so pinned running-state and transient tiles reflect every
        // workspace, and clicking a tile on another workspace jumps to it.
        // The strip comes from the cache shared with `pointer_bounds`, so it
        // is rebuilt only when the window set, the catalog, or the localized
        // label changes.
        let application_label = i18n.text(Message::Applications);
        let mut tiles: Vec<Tile> = Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            &self.all_windows,
            Some(application_label),
        )
        .clone();
        let mut n = tiles.len();
        let mut pinned_count = tiles.iter().filter(|t| t.pinned).count();
        let position = self.position;
        let vertical = position.is_vertical();
        // The strip's long axis: x for a bottom dock, y for a side dock.
        // All tile layout runs along this axis and maps to x/y at the end.
        let axis_disp = if vertical { disp.y } else { disp.x };
        let cursor_axis = if vertical { cursor.y } else { cursor.x };

        // ---- press & drag state machines --------------------------------
        // The press itself is armed after hit-testing below; this block
        // promotes an already-armed press past the drag threshold, drives
        // the live drag preview, and commits on the release edge. Clicks
        // fire on release (never on press) so the threshold gets first say.
        let pressed_edge = down && !self.prev_down;
        let released_edge = !down && self.prev_down;
        let drag = self.handle_press_and_drag(
            &tiles,
            down,
            released_edge,
            (cursor.x, cursor.y),
            (disp.x, disp.y),
            axis_disp,
            cursor_axis,
            n,
            pinned_count,
            out,
        );
        // Apply any drag commit (remove, pin, or reorder) immediately so this
        // very frame renders the updated strip with zero 1-frame flash-back
        // and every `tile.app` index remains valid for `self.apps`.
        if drag.apps_changed {
            self.apply_pending_order();
            tiles = Self::frame_tiles(
                &self.tile_cache,
                &self.apps,
                &self.all_apps,
                &self.icons,
                self.catalog_revision,
                &self.all_windows,
                Some(application_label),
            )
            .clone();
            n = tiles.len();
            pinned_count = tiles.iter().filter(|t| t.pinned).count();
        }

        // Drop eased sizes for tiles no longer present so the map does not
        // grow unbounded across long sessions.
        let live_keys: std::collections::HashSet<&str> =
            tiles.iter().map(|t| t.key.as_str()).collect();
        self.sizes.retain(|key, _| live_keys.contains(key.as_str()));

        let drag_strip = drag.drag_strip;
        let drag_section = drag.drag_section;
        let drag_insert = drag.drag_insert;

        let drag_active = self.press.as_ref().is_some_and(|press| press.dragging);
        if drag_active {
            self.drag_retire_frames = 0;
        } else if !drag.drag_ended && self.drag_retire_frames > 0 {
            self.drag_retire_frames -= 1;
        }
        let drag_removing = drag_active && drag_section == Some(DropSection::Remove);
        let remove_target = if drag_removing { 1.0 } else { 0.0 };
        if drag_active {
            self.drag_remove_progress = crate::widgets::motion::approach(
                self.drag_remove_progress,
                remove_target,
                DRAG_REMOVE_FADE_SPEED,
                dt,
                self.reduced_motion,
            );
            if remove_target == 0.0 && self.drag_remove_progress < 0.01 {
                self.drag_remove_progress = 0.0;
            }
        } else {
            self.drag_remove_progress = 0.0;
        }

        let effective_autohide = self.effective_autohide();

        let live_interactive = self.live_interactive_bounds((disp.x, disp.y));

        // Click outside an expanded autohiding dock dismisses it immediately (Escape hatch).
        if effective_autohide && self.autohide_reveal() > 0.05 && pressed_edge {
            let inside_panel = rect_contains_half_open(live_interactive, (cursor.x, cursor.y));
            let inside_menu = self.app_menu.contains(cursor.x, cursor.y, (disp.x, disp.y));
            if !inside_panel && !inside_menu {
                out.scene_changed |= self.dismiss_expanded_autohide();
            }
        }

        // Pointer activation band for magnification.
        let over_rest_bounds = rect_contains_half_open(live_interactive, (cursor.x, cursor.y));
        // The resting rectangle must stay inert while hidden. It is
        // enabled for magnification only after the Dock has begun revealing
        // (ADR-0254). An active drag freezes the wave: the drop preview and the
        // magnification spring would fight over the same slots.
        let in_band = !self.launcher_active
            && !self.collapse_pending
            && !drag_active
            && over_rest_bounds
            && (!effective_autohide || self.autohide_reveal() >= 0.2);

        let autohide_moving = self.was_autohide_animating;

        // ---- contiguous reflow layout -------------------------------------
        let eased = self.step_magnification_wave(
            &tiles,
            in_band,
            cursor_axis,
            axis_disp,
            n,
            pinned_count,
            dt,
            menu_was_open,
            autohide_moving,
            drag_active,
        );

        let (order, section_slot) = Self::drop_preview_permutation(
            drag_strip,
            drag_section,
            drag_insert,
            n,
            pinned_count,
            &tiles,
        );
        let geometry =
            self.resolve_strip_geometry(&eased, &order, section_slot, axis_disp, (disp.x, disp.y));
        let live_section_gap = geometry.section_gap;
        let surface_progress = geometry.surface_progress;
        let content_progress = geometry.content_progress;
        let panel_rect = geometry.panel_rect;
        let icon_baseline = geometry.icon_baseline;
        let mut icon_rects: Vec<Rect> = geometry.icon_rects;

        // During a reorder drag the dragged tile leaves its slot and floats
        // at the cursor, slightly enlarged; the permutation opened the gap.
        if let Some(dragged) = drag_strip {
            let s = icon_rects[dragged].w * DRAG_LIFT_SCALE;
            icon_rects[dragged] = Rect {
                x: cursor.x - s * 0.5,
                y: cursor.y - s * 0.5,
                w: s,
                h: s,
            };
        }

        // The popup belongs to a tile rather than the pointer coordinate.
        // Re-anchor every frame so it follows the tile's live spring geometry.
        out.scene_changed |= self.reanchor_app_menu(&tiles, &icon_rects);

        let dock_material = materials::surface(&self.design, SurfaceRole::Dock);
        f.set_opacity(surface_progress);
        materials::place_floating(
            f,
            "tessera-dock",
            SurfaceRole::Dock,
            &self.design,
            panel_rect,
            surface_progress,
            dock_material,
            |f| {
                f.column()
                    .with_opts(&sized(panel_rect.w, panel_rect.h))
                    .show(|_| {});
            },
        );
        f.set_opacity(1.0);

        let previous_hit = self
            .hovered_tile
            .as_ref()
            .and_then(|key| tiles.iter().position(|tile| &tile.key == key));
        let hit = if drag_active || self.launcher_active {
            None
        } else {
            hit_test_tiles(
                (cursor.x, cursor.y),
                live_interactive,
                content_progress,
                &icon_rects,
                vertical,
                previous_hit,
            )
        };

        // Draw each tile's icon, then its running dot.
        self.render_strip_content(
            f,
            &tiles,
            &icon_rects,
            drag_strip,
            position,
            icon_baseline,
            content_progress,
            panel_rect,
            &order,
            section_slot,
            live_section_gap,
            axis_disp,
            &eased,
            &geometry.centres,
        );

        // macOS drag-away-to-remove feedback: float the G2 "Remove" callout
        // bubble directly above the translucent dragged icon.
        if let Some(dragged) = drag_strip
            && self.drag_remove_progress > 0.01
        {
            let owner = icon_rects[dragged];
            let side = if owner.y >= TOOLTIP_BAND + 12.0 {
                PopupSide::Above
            } else {
                PopupSide::Below
            };
            let remove_label = i18n.text(Message::Remove);
            let layout = super::hover_preview::tooltip_layout(
                f,
                &self.design,
                remove_label,
                owner,
                (disp.x, disp.y),
                side,
            );
            super::hover_preview::render_tooltip(
                f,
                "tessera-dock-drag-remove",
                &self.design,
                remove_label,
                layout,
                self.drag_remove_progress,
            );
        }

        let right_pressed = !self.launcher_active
            && input
                .as_raw()
                .mouse_pressed
                .get(1)
                .copied()
                .unwrap_or(false);
        self.handle_pointer_interactions(
            &tiles,
            &icon_rects,
            panel_rect,
            hit,
            !self.launcher_active && pressed_edge,
            !self.launcher_active && released_edge,
            right_pressed,
            drag.suppress_release_click,
            drag.released_target,
            (cursor.x, cursor.y),
            !self.launcher_active && over_rest_bounds,
            content_progress,
            menu_was_open,
            position,
            i18n,
            out,
        );

        self.update_hover_surfaces(f, &tiles, &icon_rects, hit, (disp.x, disp.y), position);

        self.app_menu.set_design(self.design);
        // The menu's vacated footprint stays owned until the retirement budget
        // expires, not until the next render: the frame that dismisses the menu
        // (or collapses its `Options ▸` submenu) only repaints the image it
        // happened to acquire, and the other ring images would otherwise show
        // it again (ADR-0227).
        let menu_was_open = self.app_menu.is_open();
        let menu_bounds_before = menu_was_open
            .then(|| self.app_menu.damage_bounds((disp.x, disp.y)))
            .flatten();
        self.app_menu.render(f, input, &self.all_windows, i18n, out);
        let menu_now_open = self.app_menu.is_open();
        if !menu_now_open {
            self.menu_last_envelope = None;
            if menu_was_open {
                self.menu_tile = None;
                // `AppMenu::render` closes itself on a click outside it or when
                // its owned windows all vanished. Tell the shell so the popup's
                // pixels retire cleanly across all swapchain slots.
                if let Some(envelope) = menu_bounds_before {
                    Self::record_menu_damage(&mut self.menu_damage_rect, envelope);
                    self.menu_retire_frames = 5;
                }
                out.scene_changed = true;
            } else if self.menu_retire_frames > 0 {
                self.menu_retire_frames -= 1;
                if self.menu_retire_frames == 0 {
                    self.menu_damage_rect = None;
                }
            } else {
                self.menu_damage_rect = None;
            }
        } else if let Some(envelope) = self.app_menu.damage_bounds((disp.x, disp.y)) {
            let damaging = Self::envelope_to_damage_rect(envelope);
            if self.menu_last_envelope != Some(damaging) {
                self.menu_last_envelope = Some(damaging);
                Self::record_menu_damage(&mut self.menu_damage_rect, envelope);
                self.menu_retire_frames = 5;
                out.scene_changed = true;
            } else if self.menu_retire_frames > 0 {
                self.menu_retire_frames -= 1;
                if self.menu_retire_frames == 0 {
                    self.menu_damage_rect = Some(damaging);
                }
            } else {
                self.menu_damage_rect = Some(damaging);
            }
        }

        self.motion.anim_active = self.anim_active;
        self.prev_down = down;
    }

    /// The dock reserves its screen edge so tiled windows do not render under
    /// the bar (ADR-0024 chrome-aware work-area). The magnified-icon overshoot
    /// past the bar is intentionally not reserved — chrome draws over windows.
    fn reserved(&self) -> Reserved {
        if self.effective_autohide() || self.fullscreen_locked() {
            return Reserved::default();
        }
        let extent = (DOCK_PANEL_HEIGHT + DOCK_EDGE_MARGIN) as i32;
        match self.position {
            DockPosition::Top => Reserved {
                top: extent,
                bottom: 0,
                left: 0,
                right: 0,
            },
            DockPosition::Bottom => Reserved {
                top: 0,
                bottom: extent,
                left: 0,
                right: 0,
            },
            DockPosition::Left => Reserved {
                top: 0,
                bottom: 0,
                left: extent,
                right: 0,
            },
            DockPosition::Right => Reserved {
                top: 0,
                bottom: 0,
                left: 0,
                right: extent,
            },
        }
    }

    fn hot_zone_capability(&self) -> Option<tessera_desktop::hot_zone::HotZoneCapability> {
        Some(tessera_desktop::hot_zone::HotZoneTarget::Dock.capability())
    }

    fn dock_expanded(&self) -> bool {
        !self.fullscreen_locked() && (!self.effective_autohide() || self.autohide_reveal() > 0.05)
    }

    fn command(&mut self, command: &crate::component::ChromeCommand<'_>, _out: &mut ChromeEvents) {
        if let crate::component::ChromeCommand::SummonDock(slot) = command {
            self.summon(slot.as_dock_position());
        }
    }

    fn prepare_frame(
        &mut self,
        input: &Input,
        windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) {
        if self.fullscreen_locked() {
            return;
        }
        self.apply_pending_order();
        let raw = input.as_raw();
        let display = (raw.display_size.x, raw.display_size.y);
        self.last_display = Some(display);
        let obscured = self.obscured_by_windows(windows, display);
        self.set_dock_obscured(obscured);

        let dt = raw.dt_seconds.max(0.0);
        let cursor = (raw.cursor.x, raw.cursor.y);
        let drag_active = self.press.as_ref().is_some_and(|p| p.dragging);
        self.step_autohide_motion(dt, cursor, display, drag_active);
        self.autohide_stepped_in_prepass = true;
    }

    fn captures_keyboard(&self) -> bool {
        self.app_menu.is_open() || self.press.as_ref().is_some_and(|p| p.dragging)
    }

    fn key_char(&mut self, key: &KeyChar, out: &mut ChromeEvents) {
        if self.app_menu.is_open() {
            let before = self
                .last_display
                .and_then(|disp| self.app_menu.damage_bounds(disp));
            if self.app_menu.key_char(key) {
                if !self.app_menu.is_open() {
                    self.menu_tile = None;
                    self.menu_last_envelope = None;
                    if let Some(envelope) = before {
                        Self::record_menu_damage(&mut self.menu_damage_rect, envelope);
                        self.menu_retire_frames = 5;
                    }
                }
                out.scene_changed = true;
                return;
            }
        }
        if matches!(key_action(key.keysym, key.ch), KeyAction::Escape) {
            let had_drag = self.press.as_ref().is_some_and(|p| p.dragging);
            self.dismiss_transient_ui();
            if had_drag {
                out.scene_changed = true;
            }
            if self.effective_autohide() && self.autohide_reveal() > 0.0 {
                self.request_dismiss();
                self.anim_active = true;
            }
        }
    }

    /// The dock's magnify wave eases over many frames; report it as pending so
    /// the main loop keeps rendering (instead of blocking on the host queue)
    /// until every spring has rested.
    fn anim_pending(&self) -> bool {
        if self.fullscreen_locked() {
            return false;
        }
        let effective_autohide = self.effective_autohide();
        let idle_timeout = if self.dock_interacted {
            AUTOHIDE_IDLE_TIMEOUT
        } else {
            AUTOHIDE_QUICK_DISMISS_TIMEOUT
        };
        let locked = self.interaction_locked();
        let target = if effective_autohide && !locked && self.autohide_idle >= idle_timeout {
            0.0
        } else {
            1.0
        };
        let idle_counting = effective_autohide
            && !locked
            && self.autohide_reveal() > 0.001
            && self.autohide_idle > 0.0
            && self.autohide_idle < idle_timeout;
        let drag_active = self.press.as_ref().is_some_and(|p| p.dragging);
        self.anim_active || idle_counting || self.motion.anim_pending(target, drag_active)
    }

    fn damage_pending(&self) -> bool {
        self.menu_retire_frames > 0
            || self.motion.settled_drain_frames > 0
            || self.hover_drain_frames > 0
            || self.drag_retire_frames > 0
    }

    /// The dock answers for its own hover reaction with the footprint it already
    /// publishes for its animations.
    ///
    /// Moving the pointer over the bar is the most common thing that happens to
    /// a desktop, and everything it can change — a magnified tile, the G2 name
    /// callout, the context menu — is a region this component already reports
    /// per frame through [`Chrome::damage_regions`]. Without this answer the
    /// host has to treat "the pointer is over the dock" as "the whole output
    /// may have changed", so a mouse crossing the bar repainted the entire
    /// screen at the panel refresh rate.
    ///
    /// A held drag (and its swapchain retirement window) is the exception: the
    /// floating dragged icon and `"Remove"` callout can travel anywhere on the
    /// output, so it keeps the conservative full-output answer rather than
    /// claiming a bound it cannot honour.
    fn pointer_damage_regions(
        &self,
        _x: f32,
        _y: f32,
        display: (f32, f32),
        windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<Vec<Rect>> {
        if self.press.as_ref().is_some_and(|press| press.dragging) || self.drag_retire_frames > 0 {
            return None;
        }
        self.damage_regions(windows, display)
    }

    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        if self.fullscreen_locked()
            || self.press.as_ref().is_some_and(|press| press.dragging)
            || self.drag_retire_frames > 0
        {
            return None;
        }
        // The magnify wave, reveal morph, and spring overshoot all stay
        // inside the same envelope the backdrop capture uses — a strip one
        // panel thick on the dock's edge, wide enough for every tile at full
        // magnification plus overshoot.
        // Each painted body is its own region. Unioning them would make the strip
        // and a popup above it one box spanning the gap between them, which is
        // exactly the over-repaint the list exists to prevent.
        let mut regions: Vec<Rect> = Vec::new();
        let rect = self.capture_footprint(display);
        let strip = {
            // A painted shadow reaches up to twice its blur radius outside
            // the body. Repaint the full shadow envelope, including the old
            // expanded shadow while the body collapses, and round outward.
            let style = self.design.surfaces.for_role(SurfaceRole::Dock);
            let fringe = 2.0 * style.shadow_blur.max(0.0) + 1.0;
            let offset = style.shadow_offset_y;
            let x0 = (rect.x - fringe).floor().max(0.0);
            let y0 = (rect.y - fringe + offset.min(0.0)).floor().max(0.0);
            let x1 = (rect.x + rect.w + fringe).ceil().min(display.0);
            let y1 = (rect.y + rect.h + fringe + offset.max(0.0))
                .ceil()
                .min(display.1);
            tessera_primitives::Rect::new(
                x0 as i32,
                y0 as i32,
                (x1 - x0).max(0.0) as i32,
                (y1 - y0).max(0.0) as i32,
            )
        };
        Dock::push_damage(
            &mut regions,
            strip.origin.x as f32,
            strip.origin.y as f32,
            strip.size.w as f32,
            strip.size.h as f32,
        );
        if let Some(hover_rect) = self.hover_damage_rect {
            Dock::push_damage(
                &mut regions,
                hover_rect.origin.x as f32,
                hover_rect.origin.y as f32,
                hover_rect.size.w as f32,
                hover_rect.size.h as f32,
            );
        }
        // The tile context menu floats above the strip (or beside it on a side
        // dock) and is part of this component's painted output. `menu_damage_rect`
        // additionally carries the band it vacated while its anchor tile moved, so
        // a travelling popup does not strand its previous frame behind it.
        if let Some(menu) = self.menu_damage_rect {
            Dock::push_damage(
                &mut regions,
                menu.origin.x as f32,
                menu.origin.y as f32,
                menu.size.w as f32,
                menu.size.h as f32,
            );
        }
        // Tooltips float inward from the magnified tile envelope while fading.
        if self.tooltip_alpha() > 0.001 && self.tooltip_tile.is_some() {
            let style = self.design.surfaces.for_role(SurfaceRole::Tooltip);
            let fringe = 2.0 * style.shadow_blur.max(0.0) + style.shadow_offset_y.abs() + 4.0;
            let reach = if self.position.is_vertical() {
                TOOLTIP_GAP + TOOLTIP_BEAK_HEIGHT + 224.0 + fringe
            } else {
                TOOLTIP_BAND + fringe
            };
            let band = match self.position {
                DockPosition::Top => {
                    let y0 = rect.y.floor().max(0.0);
                    let y1 = (rect.y + rect.h + reach).ceil().min(display.1);
                    tessera_primitives::Rect::new(0, y0 as i32, display.0 as i32, (y1 - y0) as i32)
                }
                DockPosition::Bottom => {
                    let y1 = (rect.y + rect.h).ceil().min(display.1);
                    let y0 = (rect.y - reach).floor().max(0.0);
                    tessera_primitives::Rect::new(0, y0 as i32, display.0 as i32, (y1 - y0) as i32)
                }
                DockPosition::Left => {
                    let x1 = (rect.x + rect.w + reach).ceil().min(display.0);
                    tessera_primitives::Rect::new(0, 0, x1 as i32, display.1 as i32)
                }
                DockPosition::Right => {
                    let x0 = (rect.x - reach).floor().max(0.0);
                    tessera_primitives::Rect::new(
                        x0 as i32,
                        0,
                        (display.0 - x0).ceil() as i32,
                        display.1 as i32,
                    )
                }
            };
            Dock::push_damage(
                &mut regions,
                band.origin.x as f32,
                band.origin.y as f32,
                band.size.w as f32,
                band.size.h as f32,
            );
        }
        Some(regions)
    }

    fn painted_regions(&self, windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        if self.press.as_ref().is_some_and(|press| press.dragging) || self.drag_retire_frames > 0 {
            // The dragged tile and "Remove" callout follow the pointer beyond
            // the dock strip, and must retire cleanly across swapchain slots.
            return None;
        }
        // The retained strip, hover callout, and context menu are included even
        // while stationary, together with their shadow and magnification reach.
        self.damage_regions(windows, display)
    }

    fn requires_composition(&self) -> bool {
        if self.fullscreen_locked() {
            return false;
        }
        if self.effective_autohide()
            && self.autohide_reveal() <= 0.001
            && self.motion.settled_drain_frames == 0
            && self.menu_retire_frames == 0
            && self.hover_drain_frames == 0
            && self.drag_retire_frames == 0
        {
            return false;
        }
        true
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::ReducedMotion(reduced) => self.reduced_motion = reduced,
            ChromeUpdate::Windows {
                windows,
                identity_changed,
                ..
            } => {
                // The dock's only per-window question is "does a window now
                // cover my strip", and that depends on placement, which every
                // push carries. `identity_changed` would be a stricter trigger
                // than the answer needs.
                let _ = identity_changed;
                self.update_windows(windows);
            }
            ChromeUpdate::SpaceUse(space_use) => self.apply_space_use(space_use),
            ChromeUpdate::AllWindows {
                windows,
                identity_changed,
                membership_changed,
            } => {
                // The running-window strip draws one icon per window and labels
                // it from identity: it must rebuild when either changes, and
                // must not rebuild because a window moved.
                if identity_changed || membership_changed {
                    self.update_all_windows(windows);
                }
            }
            ChromeUpdate::Scale(scale) => self.scale = scale,
            ChromeUpdate::Appearance(design) => {
                self.design = *design;
                self.app_menu.update(update);
            }
            ChromeUpdate::AppCatalog(catalog) => self.update_app_catalog(catalog),
            ChromeUpdate::LauncherActive(active) => {
                if active && !self.launcher_active {
                    self.dismiss_transient_ui();
                    self.anim_active = true;
                }
                self.launcher_active = active;
            }
            _ => {}
        }
    }

    fn captures_pointer(
        &self,
        x: f32,
        y: f32,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        if self.fullscreen_locked() || self.launcher_active {
            return false;
        }
        if self.press.as_ref().is_some_and(|press| press.dragging) {
            return true;
        }
        if self.app_menu.contains(x, y, display) {
            return true;
        }
        let effective_autohide = self.effective_autohide();
        if effective_autohide && self.autohide_reveal() <= 0.001 {
            return false;
        }
        rect_contains_half_open(self.live_interactive_bounds(display), (x, y))
    }

    /// The same decision as [`Chrome::captures_pointer`], as rectangles.
    fn input_region(
        &self,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Vec<Rect> {
        if self.fullscreen_locked() || self.launcher_active {
            return Vec::new();
        }
        if self.press.as_ref().is_some_and(|press| press.dragging) {
            return crate::component::full_output_region(true, display);
        }
        let mut region: Vec<Rect> = self.app_menu.input_rects(display);
        let effective_autohide = self.effective_autohide();
        if effective_autohide && self.autohide_reveal() <= 0.001 {
            return region;
        }
        region.push(self.live_interactive_bounds(display));
        region
    }

    fn persistent_decoration(&self) -> bool {
        true
    }

    fn minimize_targets(
        &self,
        display: (f32, f32),
        out: &mut Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)>,
    ) {
        out.extend(Dock::minimize_targets(self, display));
    }

    fn cursor_shape_at(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<CursorShape> {
        Some(if self.press.as_ref().is_some_and(|press| press.dragging) {
            CursorShape::Grabbing
        } else {
            CursorShape::Default
        })
    }
}

impl Dock {
    /// Apply the optimistic half of a reorder commit: re-sort the pinned/live
    /// app list locally so the strip never waits on the catalog round-trip.
    ///
    /// Called from both the pre-pass and `render` so the tile order the two
    /// observe is identical on the frame after a drag commit. The reconciling
    /// catalog push clears `pending_order` in `update_app_catalog`; the idempotent
    /// `take` makes a second call a no-op.
    pub(super) fn apply_pending_order(&mut self) {
        if let Some(order) = self.pending_order.take() {
            self.apps.sort_by_key(|app| {
                order
                    .iter()
                    .position(|id| id == &app.entry.id)
                    .unwrap_or(usize::MAX)
            });
            self.catalog_revision = self.catalog_revision.wrapping_add(1);
        }
    }

    /// Resolve the live Dock strip layout (see [`StripGeometry`]).
    ///
    /// `order` maps preview slot → tile index, and `section_slot` is the slot
    /// where the transient section begins. Callers pass the drag permutation
    /// when a reorder drag is in flight, otherwise the identity order with the
    /// pinned boundary.
    pub(super) fn resolve_strip_geometry(
        &self,
        eased: &[f32],
        order: &[usize],
        section_slot: usize,
        axis_disp: f32,
        display: (f32, f32),
    ) -> StripGeometry {
        let position = self.position;
        let effective_autohide = self.effective_autohide();
        let n = eased.len();
        // The section boundary replaces the ordinary tile gap with the wider
        // section gap; the boundary slot is inert once it falls past the strip.
        let section_gap = if section_slot < order.len() {
            DOCK_SECTION_GAP
        } else {
            0.0
        };
        let extra = if section_gap > 0.0 {
            (section_gap - DOCK_TILE_GAP).max(0.0)
        } else {
            0.0
        };
        let bar_len =
            DockState::strip_length(order.iter().map(|&i| eased[i]), DOCK_TILE_GAP, DOCK_PAD)
                + extra;
        let bar_axis_origin = (axis_disp - bar_len) * 0.5;
        let centres = strip_centres(eased, order, bar_axis_origin, section_slot, section_gap);
        let surface_progress = if effective_autohide {
            self.autohide_reveal().clamp(0.0, 1.0)
        } else {
            1.0
        };
        let content_progress = surface_progress;
        let panel_rect = if effective_autohide {
            Self::revealed_panel_rect(position, display, bar_len, self.autohide_reveal())
        } else {
            Self::panel_rect_for(position, bar_len, display)
        };
        let icon_baseline = Self::icon_baseline_for(position, panel_rect, 1.0);
        let icon_rects: Vec<Rect> = (0..n)
            .map(|i| {
                let s = eased[i].max(0.0);
                let centre_axis = centres[i];
                match position {
                    DockPosition::Top => Rect {
                        x: centre_axis - s * 0.5,
                        y: icon_baseline,
                        w: s,
                        h: s,
                    },
                    DockPosition::Bottom => Rect {
                        x: centre_axis - s * 0.5,
                        y: icon_baseline - s,
                        w: s,
                        h: s,
                    },
                    DockPosition::Left => Rect {
                        x: icon_baseline,
                        y: centre_axis - s * 0.5,
                        w: s,
                        h: s,
                    },
                    DockPosition::Right => Rect {
                        x: icon_baseline - s,
                        y: centre_axis - s * 0.5,
                        w: s,
                        h: s,
                    },
                }
            })
            .collect();
        StripGeometry {
            section_gap,
            centres,
            surface_progress,
            content_progress,
            panel_rect,
            icon_baseline,
            icon_rects,
        }
    }

    pub(crate) fn step_autohide_motion(
        &mut self,
        dt: f32,
        cursor: (f32, f32),
        display: (f32, f32),
        drag_active: bool,
    ) {
        if self.fullscreen_locked() {
            return;
        }
        if (self.autohide_reveal() - self.motion.reveal_value()).abs() > 0.002 {
            self.motion.reveal = SpringState::new(self.autohide_reveal());
        }
        let position = self.position;
        let effective_autohide = self.effective_autohide();
        let vertical = position.is_vertical();
        let axis_disp = if vertical { display.1 } else { display.0 };
        let cursor_axis = if vertical { cursor.1 } else { cursor.0 };
        let (n, pinned_count, rest_bounds, tile_keys) = {
            let tiles = Self::frame_tiles(
                &self.tile_cache,
                &self.apps,
                &self.all_apps,
                &self.icons,
                self.catalog_revision,
                &self.all_windows,
                None,
            );
            let n = tiles.len();
            let pinned_count = tiles.iter().filter(|t| t.pinned).count();
            let rest_bounds = Self::rest_bounds(n, pinned_count, position, display);
            let keys = if self.sizes.is_empty() {
                Vec::new()
            } else {
                tiles.iter().map(|t| t.key.clone()).collect()
            };
            (n, pinned_count, rest_bounds, keys)
        };
        let live_interactive = self.live_interactive_bounds(display);
        // Out-of-display sentinel coordinates (e.g. `wl_pointer.leave` -> AWAY)
        // represent pointer absence rather than a directional retreat swipe
        // (ADR-0298). Never feed them into hover/retreat checks or poison
        // `last_cursor` with them.
        let cursor_in_display =
            cursor.0 >= 0.0 && cursor.1 >= 0.0 && cursor.0 <= display.0 && cursor.1 <= display.1;

        let idle_timeout = if self.dock_interacted {
            AUTOHIDE_IDLE_TIMEOUT
        } else {
            AUTOHIDE_QUICK_DISMISS_TIMEOUT
        };

        let over_dock_trigger = !self.collapse_pending
            && !self.dismiss_latched
            && (!effective_autohide || self.autohide_reveal() > 0.001)
            && rect_contains_half_open(live_interactive, cursor);

        let retreating = effective_autohide
            && cursor_in_display
            && self.autohide_reveal() > 0.001
            && self.autohide_reveal() < 0.999
            && detect_cursor_retreat(position, cursor, self.last_cursor, rest_bounds);
        self.last_cursor = cursor_in_display.then_some(cursor);

        let keeps_revealed = over_dock_trigger && !retreating;
        let menu_open = self.app_menu.is_open();
        let locked = self.interaction_locked();

        if effective_autohide {
            if keeps_revealed || locked {
                self.autohide_idle = 0.0;
            } else if retreating {
                self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
                self.dismiss_latched = true;
            } else if self.autohide_reveal() > 0.001 {
                self.autohide_idle += dt;
            }
        }

        let target_reveal = if effective_autohide && !locked && self.autohide_idle >= idle_timeout {
            0.0
        } else {
            1.0
        };

        self.motion
            .advance_reveal(target_reveal, dt, self.reduced_motion);

        if self.launcher_active
            || self.collapse_pending
            || self.dismiss_latched
            || (effective_autohide && self.autohide_reveal() < 0.2)
        {
            if self.hover_surface_bounds.is_some() {
                self.dismiss_hover_surface();
            }
            self.tooltip_tile = None;
            self.reset_tooltip_fade();
        }

        let is_settled = !self.motion.reveal_animating(target_reveal);
        if is_settled && target_reveal == 0.0 {
            self.dock_interacted = false;
            self.collapse_pending = false;
            self.dismiss_latched = false;
        }
        self.was_autohide_animating = !is_settled;

        // Advance tile magnification springs in the pre-pass whenever tiles are
        // already initialized so `body_rect` (`visual_panel_bounds`)
        // and `damage_regions` observe the exact same frame-T geometry as `render`.
        let mut unsettled = false;
        if !tile_keys.is_empty() {
            let over_rest_bounds =
                rect_contains_half_open(self.live_interactive_bounds(display), cursor);
            let in_band = !self.launcher_active
                && !self.collapse_pending
                && !drag_active
                && over_rest_bounds
                && (!effective_autohide || self.autohide_reveal() >= 0.2);
            let magnify_axis = cursor_axis;
            let mut eased = Vec::with_capacity(tile_keys.len());
            for (i, key) in tile_keys.iter().enumerate() {
                let target = Self::magnification_target(
                    in_band,
                    magnify_axis,
                    Self::rest_centre_estimate(i, n, pinned_count, axis_disp),
                );
                // A key absent from the spring table only happens when the tile
                // set changed since the table was primed. Seed it with the same
                // birth value `render` uses so the pre-pass geometry matches the
                // frame this tile is first painted, instead of a rest-sized
                // placeholder that would misplace the hover hit-test.
                let state = self.sizes.entry(key.clone()).or_insert(SpringState {
                    value: if menu_open {
                        DOCK_TILE
                    } else {
                        DOCK_TILE_BIRTH
                    },
                    velocity: 0.0,
                });
                if menu_open {
                    state.velocity = 0.0;
                    eased.push(state.value);
                    continue;
                }
                eased.push(Self::spring(state, target, dt, self.reduced_motion));
                let drifting = (state.value - target).abs() > 0.15 || state.velocity.abs() > 0.5;
                unsettled |= drifting;
            }
            // The bubble's owner is released by `render`, which is the pass that
            // knows where the tiles were painted (see the note on the dwell
            // timer below). Nothing here may re-run the hit test: a second
            // resolution from a second copy of the geometry disagreed with the
            // painted frame and released the bubble the moment it appeared.
            if self.was_magnific_animating && !unsettled {
                self.motion.settled_drain_frames = SETTLED_DRAIN_FRAMES;
            }
            self.was_magnific_animating = unsettled;
            self.sizes_stepped_in_prepass = true;
        }

        // Advance the dwell and the bubble's fade in the pre-pass, not in
        // `render`: they are *time*, and `anim_active` is recomputed here before
        // the damage assessment reads it, so an `|=` written during the previous
        // `render` never reaches the frame clock.
        //
        // Which tile is hovered is deliberately **not** resolved here. The hit
        // test needs the frame's painted geometry, and the dock resolves that
        // geometry twice: once in this pre-pass (for the springs and the damage
        // envelope) and once in `render` (for the paint). Those two resolutions
        // must agree, and until they share one source they do not, so the hover
        // is resolved by the pass that actually paints. The timer below is the
        // part that has to be here, because the clock reads it here.
        if !self.app_menu.is_open() {
            if self.hovered_tile.is_some() {
                self.hover_elapsed += dt;
            }
            let wants_tooltip = self.hovered_tile.is_some() && self.hover_elapsed >= TOOLTIP_DWELL;
            if wants_tooltip {
                self.dock_interacted = true;
                self.tooltip_tile.clone_from(&self.hovered_tile);
            }
            let target = if wants_tooltip { 1.0 } else { 0.0 };
            self.motion.advance_tooltip(target, dt, self.reduced_motion);
            if target == 0.0 && self.tooltip_alpha() < 0.001 {
                self.motion.tooltip_alpha = 0.0;
                self.tooltip_tile = None;
            }
        }

        self.anim_active =
            !is_settled || unsettled || drag_active || self.hover_surface_animating();
        self.motion.anim_active = self.anim_active;
    }

    /// Whether the hover dwell timer or the tooltip callout fade is actively
    /// advancing and requires the compositor frame clock to keep ticking.
    pub(super) fn hover_surface_animating(&self) -> bool {
        if self.app_menu.is_open() {
            return false;
        }
        let tooltip_waiting = self.hovered_tile.is_some() && self.hover_elapsed < TOOLTIP_DWELL;
        let target = if self.tooltip_tile.is_some() {
            1.0
        } else {
            0.0
        };
        let tooltip_fading = (target - self.tooltip_alpha()).abs() > 0.001;
        tooltip_waiting || tooltip_fading
    }

    /// Whether a sub-interaction the user started is holding the dock open.
    ///
    /// Three states veto the collapse, and each is a gesture rather than a
    /// position:
    ///
    /// * a **drag** is in flight (a tile being reordered) — the pointer leaves
    ///   the bar by definition;
    /// * a **popup** owned by the dock is open (the app context menu) — the
    ///   pointer lives inside the popup, not the bar;
    /// * a **control is held** (a press that has not resolved), because a press
    ///   that ends outside the bar is still the same gesture.
    ///
    /// Hover is deliberately absent: a pointer resting on a tile is already
    /// covered by the reveal corridor, and treating presence as a lock would let
    /// a parked pointer hold the dock open forever.
    #[must_use]
    pub fn interaction_locked(&self) -> bool {
        let dragging = self.press.as_ref().is_some_and(|press| press.dragging);
        dragging || self.app_menu.is_open() || self.press.is_some()
    }

    /// The bar's inner baseline: the edge icons grow away from.
    ///
    /// Icons are anchored to the baseline strip on the panel's inner side and
    /// grow toward the screen centre; as content drains into the collapsed
    /// handle they converge on the same edge-centre sink as the panel and their
    /// size reaches zero before the stadium settles.
    fn icon_baseline_for(position: DockPosition, panel_rect: Rect, content_progress: f32) -> f32 {
        match position {
            DockPosition::Top => panel_rect.y + DOCK_BASELINE_INSET * content_progress,
            DockPosition::Bottom => {
                panel_rect.y + panel_rect.h - DOCK_BASELINE_INSET * content_progress
            }
            DockPosition::Left => panel_rect.x + DOCK_BASELINE_INSET * content_progress,
            DockPosition::Right => {
                panel_rect.x + panel_rect.w - DOCK_BASELINE_INSET * content_progress
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn body_rect(&self, display: (f32, f32)) -> Option<Rect> {
        if self.fullscreen_locked() {
            return None;
        }
        if self.effective_autohide() && self.autohide_reveal() <= 0.001 {
            return None;
        }
        Some(self.visual_panel_bounds(display))
    }
}

/// Frame-stable Dock strip geometry, resolved once from the eased tile
/// widths, a preview `order` permutation, and the section boundary.
///
/// Both the compositor pre-pass ([`Dock::step_autohide_motion`], which must
/// publish frame-T geometry to `damage_regions` and `bodies`) and
/// `render` (which paints it) derive their layout from
/// [`Dock::resolve_strip_geometry`], so the panel rect, tile centres, icon
/// rects, and drain progress can never disagree (ADR-0171, ADR-0180).
pub(super) struct StripGeometry {
    pub(super) section_gap: f32,
    pub(super) centres: Vec<f32>,
    pub(super) surface_progress: f32,
    pub(super) content_progress: f32,
    pub(super) panel_rect: Rect,
    pub(super) icon_baseline: f32,
    pub(super) icon_rects: Vec<Rect>,
}

/// The running axis offset of each tile's centre, first to last in preview
/// `order`. `section_slot` is the slot in `order` where the transient section
/// begins: that boundary keeps the wider section gap instead of the ordinary
/// tile gap — the same total the resting geometry (`rest_centre_estimate`,
/// `rest_bounds`, the bar length) assumes, so a settled strip lands exactly
/// on the interaction model's geometry and the section divider keeps equal
/// clearance on both sides.
pub(super) fn strip_centres(
    eased: &[f32],
    order: &[usize],
    bar_axis_origin: f32,
    section_slot: usize,
    section_gap: f32,
) -> Vec<f32> {
    let mut centres = vec![0.0_f32; eased.len()];
    let mut next_axis = bar_axis_origin + DOCK_PAD;
    for (slot, tile_index) in order.iter().copied().enumerate() {
        if slot > 0 {
            let gap = if slot == section_slot {
                section_gap
            } else {
                DOCK_TILE_GAP
            };
            next_axis += gap;
        }
        centres[tile_index] = next_axis + eased[tile_index] * 0.5;
        next_axis += eased[tile_index];
    }
    centres
}

/// Snap a hairline's logical center to the device pixel grid and give it
/// exactly one device pixel of width.
pub(super) fn snapped_hairline(center: f32, scale: f32) -> (f32, f32) {
    let scale = scale.max(1.0);
    ((center * scale).round() / scale, 1.0 / scale)
}

/// Which tile the pointer is over, with hysteresis so a resting pointer has a
/// stable answer.
///
/// `previous` is the tile the last frame reported. It is not an optimization:
/// it is what makes the function a *function*. Two neighbouring tiles are
/// magnified to the same size around a pointer that sits at their midpoint, so
/// their centres are equidistant to within float noise. Without hysteresis the
/// winner is decided by which side the noise fell on that frame, and the answer
/// alternates. Everything downstream treats a hover *change* as a discrete
/// event — it restarts the name bubble's 0.3 s dwell, releases the previous
/// tile's popover, and requests a repaint — so an alternating answer means the
/// dwell is restarted every other frame and the bubble never appears at all
/// (ADR-0177, ADR-0217). The measured symptom was a bubble that took 121 frames
/// to fade in where its own dwell is 36.
///
/// The incumbent therefore wins every tie within [`HIT_HYSTERESIS_PX`]. A real
/// move — the pointer travelling further than that toward another tile — still
/// changes the answer, because the challenger has to be *meaningfully* closer,
/// not merely closer.
pub(super) fn hit_test_tiles(
    cursor: (f32, f32),
    live_interactive: Rect,
    content_progress: f32,
    icon_rects: &[Rect],
    vertical: bool,
    previous: Option<usize>,
) -> Option<usize> {
    if content_progress <= 0.01 || !rect_contains_half_open(live_interactive, cursor) {
        return None;
    }

    let mut hit = None;
    let mut best = f32::MAX;
    let cursor_axis = if vertical { cursor.1 } else { cursor.0 };
    for (i, rect) in icon_rects.iter().enumerate() {
        // Tiles are square, so either dimension reads the axis centre.
        let centre = if vertical {
            rect.y + rect.h * 0.5
        } else {
            rect.x + rect.w * 0.5
        };
        // A tile's hit reach is half the widest the tile can become, plus half
        // the gap. It is a constant of the layout, not a function of any frame.
        //
        // Two requirements pull in opposite directions and the fixed point
        // between them is "no feedback":
        //
        // - The reach must cover the *painted* tile. Two magnified tiles sit
        //   ~10 px apart, and a pointer in that band is over the pair; sizing
        //   from the resting `DOCK_TILE` leaves the band dead.
        // - The reach must not depend on the size this frame paints. That size
        //   is an output of the hover, so a reach derived from it chases the
        //   pointer into the seam (ADR-0177).
        //
        // `DOCK_TILE_MAX` is the ceiling the magnification spring is clamped to,
        // so half of it covers every size the tile can ever paint, and it is a
        // constant — so the hit cannot feed back into it.
        let half = DOCK_TILE_MAX * 0.5 + DOCK_TILE_GAP * 0.5;
        let distance = (cursor_axis - centre).abs();
        if distance > half {
            continue;
        }
        // Hysteresis: the incumbent's distance is discounted, so a challenger
        // has to be clearly nearer to take the hover away.
        let scored = if Some(i) == previous {
            distance - HIT_HYSTERESIS_PX
        } else {
            distance
        };
        if scored < best {
            best = scored;
            hit = Some(i);
        }
    }
    hit
}

/// Whether `entry` is the desktop entry a running `app_id` belongs to. The
/// match mirrors the launcher's running-app heuristic: `StartupWMClass`,
/// the desktop-id stem, or the icon name (case-insensitive).
pub(super) fn entry_matches_app_id(entry: &Entry, app_id: &str) -> bool {
    let want = app_id.to_ascii_lowercase();
    if want.is_empty() {
        return false;
    }
    entry
        .startup_wm_class
        .as_deref()
        .is_some_and(|wm| wm.to_ascii_lowercase() == want)
        || entry
            .id
            .trim_end_matches(".desktop")
            .eq_ignore_ascii_case(app_id)
        || entry
            .icon
            .as_deref()
            .is_some_and(|icon| icon.eq_ignore_ascii_case(app_id))
}

/// A fixed-size, transparent container used to force a placed surface (whose
/// `rect` is only an anchor, not a size) to a known width and height.
pub(super) fn sized(w: f32, h: f32) -> LayoutOpts {
    LayoutOpts {
        width: w,
        height: h,
        ..Default::default()
    }
}

/// A fixed-size container that paints a rounded `bg` — the reliable filled-rect
/// primitive (optics-ui paints a container's background at its solved size).
pub(super) fn sized_fill(w: f32, h: f32, bg: Color, radius: f32) -> LayoutOpts {
    LayoutOpts {
        width: w,
        height: h,
        bg,
        corner_radii: optics_ui::CornerRadii::uniform(radius),
        ..Default::default()
    }
}

/// A single icon tile: no fill, no border, no padding — just the raster icon.
pub(super) fn tile_opts() -> LayoutOpts {
    LayoutOpts {
        bg: Color::TRANSPARENT,
        border: Color::TRANSPARENT,
        border_width: 0.0,
        corner_radii: optics_ui::CornerRadii::uniform(0.0),
        padding: optics_ui::Insets::ZERO,
        cross: Align::Center,
        ..surface_layout()
    }
}
