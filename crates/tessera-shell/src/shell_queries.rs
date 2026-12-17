use super::*;

impl Shell {
    /// Whether any registered component currently captures keyboard input
    /// (e.g. an open launcher). The main loop checks this to decide whether to
    /// route key events to [`Shell::key_char`] or forward them to the focused
    /// client.
    pub fn captures_keyboard(&self) -> bool {
        self.keyboard_owner().is_some()
    }

    fn keyboard_owner(&self) -> Option<usize> {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components.iter().rposition(|component| {
            participates_in_shell_pass(
                component.as_ref(),
                self.screenshot_freeze,
                modal_active,
                window_switcher_active,
                exclusive_presentation_active,
            ) && component.captures_keyboard()
        })
    }

    pub fn text_input_state(&self) -> Option<tessera_primitives::input::TextInputState> {
        self.components[self.keyboard_owner()?].text_input_state()
    }

    pub fn edit_text(&mut self, edit: crate::widgets::text_field::TextEdit) {
        if let Some(index) = self.keyboard_owner() {
            self.components[index].edit_text(edit, &mut self.events);
            self.dirty = true;
        }
    }

    /// Whether compositor chrome owns pointer input at `(x, y)`. Components
    /// use the same window/workspace snapshot they render, so routing and
    /// visuals agree for the frame.
    pub fn captures_pointer_at(&self, x: f32, y: f32, display: (f32, f32)) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .any(|c| c.captures_pointer(x, y, display, &self.windows, &self.workspaces))
    }

    /// The output-logical rectangles where participating components take the
    /// pointer this frame: the shell panel's input region (ADR-0297).
    #[must_use]
    pub fn input_region(&self, display: (f32, f32)) -> Vec<optics_ui::Rect> {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .flat_map(|component| component.input_region(display, &self.windows, &self.workspaces))
            .collect()
    }

    /// The output-logical rectangles a pointer move to `(x, y)` can repaint, or
    /// `None` when that cannot be bounded.
    ///
    /// A pointer move is the one input with no pixel footprint of its own: it
    /// only matters because chrome under the cursor reacts to it. The damage
    /// assessment therefore needs to know *where* that reaction can land. It
    /// used to answer with [`None`] whenever any component captured the
    /// pointer, on the premise that "chrome reacts somewhere in its own band".
    /// That premise holds for a bar and fails for a component that owns most of
    /// the output — an open Control Center, Pivot — where a single mouse
    /// movement repainted the whole screen at the panel's refresh rate.
    ///
    /// Components that capture the pointer answer through
    /// [`Chrome::pointer_damage_regions`]. A component that cannot bound its
    /// own hover reaction keeps returning [`None`], which stays the
    /// conservative full-output verdict — the point is not to guess a band, it
    /// is to let chrome that already knows its footprint say so.
    #[must_use]
    pub fn pointer_damage_regions(
        &self,
        x: f32,
        y: f32,
        display: (f32, f32),
    ) -> Option<Vec<tessera_primitives::Rect>> {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        let mut regions: Vec<tessera_primitives::Rect> = Vec::new();
        for component in self.components.iter().filter(|component| {
            participates_in_shell_pass(
                component.as_ref(),
                self.screenshot_freeze,
                modal_active,
                window_switcher_active,
                exclusive_presentation_active,
            )
        }) {
            if !component.captures_pointer(x, y, display, &self.windows, &self.workspaces) {
                continue;
            }
            // `?` is deliberate: one component that cannot localize its hover
            // reaction is a genuine full-output instruction.
            for rect in
                component.pointer_damage_regions(x, y, display, &self.windows, &self.workspaces)?
            {
                let x0 = rect.x.floor();
                let y0 = rect.y.floor();
                let x1 = (rect.x + rect.w).ceil();
                let y1 = (rect.y + rect.h).ceil();
                let rect = tessera_primitives::Rect::new(
                    x0 as i32,
                    y0 as i32,
                    (x1 - x0).max(0.0) as i32,
                    (y1 - y0).max(0.0) as i32,
                );
                if !rect.is_empty() {
                    regions.push(rect);
                }
            }
        }
        Some(regions)
    }

    /// Cursor requested by the topmost chrome component at `(x, y)`, or
    /// `None` when the pointer belongs to a client. Components are visited in
    /// reverse registration order because that is their visual stacking order.
    ///
    /// Once a chrome component captures the pointer, chrome owns the cursor
    /// (falling back to mode hints from `optics_ui` and then
    /// [`CursorShape::Default`]) so the underlying client's cursor shape never
    /// bleeds onto shell chrome.
    pub fn cursor_shape_at(&self, x: f32, y: f32, display: (f32, f32)) -> Option<CursorShape> {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .rev()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .find(|component| {
                component.captures_pointer(x, y, display, &self.windows, &self.workspaces)
            })
            .map(|component| {
                component
                    .cursor_shape_at(x, y, display, &self.windows, &self.workspaces)
                    .or_else(|| {
                        self.cursor_hint()
                            .filter(|shape| *shape != CursorShape::Pointer)
                    })
                    .unwrap_or(CursorShape::Default)
            })
    }

    /// Semantic cursor shape requested by the UI framework on the last frame, if any.
    pub fn cursor_hint(&self) -> Option<CursorShape> {
        CursorShape::from_hint(self.ui.cursor_hint())
    }

    /// Replace the host application catalog and push it to every registered
    /// component. The shell keeps a copy to seed components added later.
    ///
    /// Invalidates any retained snapshots before the caller drops the previous
    /// icon cache: compiled display lists carry raw `optics_gfx_image*` pointers
    /// from the prior catalog, so replaying `last_good_scene` after an icon
    /// swap would dereference freed textures.
    pub fn set_app_catalog(&mut self, catalog: AppCatalog) {
        self.catalog = catalog;
        self.pending_scene = None;
        self.last_good_scene = None;
        self.backdrop_bodies.clear();
        self.dirty = true;
        for component in self.components.iter_mut() {
            component.update(ChromeUpdate::AppCatalog(&self.catalog));
        }
    }

    /// Feed one resolved key event to every registered component. Components
    /// with keyboard-owned state, such as the launcher or an application
    /// context menu, override [`Chrome::key_char`]; others no-op.
    pub fn key_char(&mut self, kc: tessera_primitives::input::KeyChar) {
        self.dirty = true;
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        let immersive_active = modal_active
            || window_switcher_active
            || self.immersive_elsewhere
            || self.components.iter().any(|component| {
                component.pivot_active() || component.sheet_active() || component.overview_active()
            });
        let dock_expanded = self.dock_expanded_elsewhere
            || self
                .components
                .iter()
                .any(|component| component.dock_expanded());
        for component in &mut self.components {
            component.update(ChromeUpdate::LauncherActive(immersive_active));
            component.update(ChromeUpdate::DockExpanded(dock_expanded));
        }
        let freeze = self.screenshot_freeze;
        let events = &mut self.events;
        for component in self.components.iter_mut() {
            if participates_in_shell_pass(
                component.as_ref(),
                freeze,
                modal_active,
                window_switcher_active,
                exclusive_presentation_active,
            ) {
                component.key_char(&kc, events);
            }
        }
    }

    /// Fire the global Pivot hotkey. Opening Pivot closes other modal
    /// surfaces so only one captures keyboard input.
    pub fn toggle_pivot(&mut self) {
        let opening = !self
            .components
            .iter()
            .any(|component| component.pivot_active());
        if opening {
            self.close_sheets();
            self.broadcast_command(ChromeCommand::CloseOverview);
        }
        self.broadcast_command(ChromeCommand::TogglePivot);
    }

    /// The union of every component's [`Chrome::reserved`] edges — the space
    /// tiled windows should avoid. Summed per edge.
    pub fn reserved(&self) -> Reserved {
        let mut r = Reserved::default();
        for c in &self.components {
            let c = c.reserved();
            r.top += c.top;
            r.bottom += c.bottom;
            r.left += c.left;
            r.right += c.right;
        }
        r
    }

    /// Whether any registered component has a multi-frame animation in flight.
    /// The main loop consults this to decide whether to keep ticking frames
    /// (advance the animation) or block on the host event queue for the next
    /// wakeup. Also folds in optics-ui's own eased-value state so hover/active
    /// fades on optics-ui widgets (buttons, etc.) settle correctly.
    ///
    /// A caret blink is deliberately **absent** (Optics ADR-0151). This query
    /// means "the display is being driven at its own rate", and a 2 Hz blink
    /// does not justify that: wiring it in here would make every focused text
    /// field render at the panel refresh rate. The caret contributes a *paint*
    /// through [`Self::caret_flip_pending`] and an idle *tick* through
    /// [`Self::next_animation_deadline`], which are the two facts it actually
    /// owns.
    pub fn anim_pending(&self) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        if self
            .components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .any(|c| c.anim_pending())
        {
            return true;
        }
        self.ui.anim_pending()
    }

    /// Whether any participating component owes a bounded **damage-repair**
    /// frame (a retirement window for pixels it just removed). Kept separate
    /// from [`Self::anim_pending`]: a repair budget must not be mistaken for a
    /// value still in motion, and it must go false on its own.
    #[must_use]
    pub fn damage_pending(&self) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .any(|component| component.damage_pending())
    }

    /// The output-logical rectangles this frame's chrome scene repaints, or
    /// `None` when a participating component cannot state its footprint.
    ///
    /// Chrome damage has two independent triggers and both are answered here:
    ///
    /// * `scene_changed` — a component mutated its own presentation structure
    ///   (a dock tile's context menu opening or closing). The whole scene was
    ///   rebuilt, so every participating component repainted its pixels.
    /// * otherwise — only components with an animation in flight repaint, plus
    ///   optics-ui's own eased values and caret blink.
    ///
    /// optics-ui reports its damage through [`optics_ui::Ui::damage_rects`], which
    /// localizes per placed body and per drawn leaf, so a settling widget
    /// narrows the repaint exactly like a component's [`Chrome::damage_regions`].
    /// Only a component that returns `None` widens the frame — that is a genuine
    /// "repaint everything" instruction and is preserved as such.
    ///
    /// This describes *chrome* damage only. Client windows, the software cursor,
    /// and the backdrop-effect source have their own paths and are unioned by the
    /// host separately.
    pub fn chrome_damage_regions(
        &self,
        display: (f32, f32),
        scene_changed: bool,
    ) -> Option<Vec<tessera_primitives::Rect>> {
        self.component_regions(
            |component| scene_changed || component.anim_pending() || component.damage_pending(),
            |component| component.damage_regions(&self.windows, display),
        )
    }

    /// Conservative painted footprint before or after a scene membership
    /// change. A visible component without a bound requires a full repaint.
    pub fn painted_regions(&self, display: (f32, f32)) -> Option<Vec<tessera_primitives::Rect>> {
        self.component_regions(
            |component| component.requires_composition(),
            |component| component.painted_regions(&self.windows, display),
        )
    }

    fn component_regions(
        &self,
        include: impl Fn(&dyn Chrome) -> bool,
        footprint: impl Fn(&dyn Chrome) -> Option<Vec<optics_ui::Rect>>,
    ) -> Option<Vec<tessera_primitives::Rect>> {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        // Rectangles stay disjoint. Unioning them into one bounding box is what
        // makes a regional repaint worthless in practice: the HUD sits at the top
        // of the output and the Dock at the bottom, so their union is the whole
        // panel. The compositor's damage list is a list precisely so unrelated
        // regions stay unrelated (ADR-0203).
        let mut regions: Vec<tessera_primitives::Rect> = Vec::new();
        for component in self
            .components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .filter(|component| include(component.as_ref()))
        {
            // `?` is deliberate: a component that cannot localize its own paint
            // is a genuine "repaint everything" instruction.
            for rect in footprint(component.as_ref())? {
                /* Outward on both edges: flooring the origin and ceiling only the
                 * extent leaves the far edge short, which under-covers. */
                let x0 = rect.x.floor();
                let y0 = rect.y.floor();
                let x1 = (rect.x + rect.w).ceil();
                let y1 = (rect.y + rect.h).ceil();
                let rect = tessera_primitives::Rect::new(
                    x0 as i32,
                    y0 as i32,
                    (x1 - x0).max(0.0) as i32,
                    (y1 - y0).max(0.0) as i32,
                );
                if !rect.is_empty() {
                    regions.push(rect);
                }
            }
        }
        // Optics reports changed, added and removed paint from the last
        // build. Read it for static updates as well as animation and caret ticks.
        if self.pending_scene.is_some() {
            let mut buffer = [optics_ui::Rect::default(); UI_DAMAGE_CAPACITY];
            let count = self.ui.damage_rects(&mut buffer);
            for damage in buffer.iter().take(count) {
                // Optics already rounds outward to whole logical pixels.
                let rect = tessera_primitives::Rect::new(
                    damage.x as i32,
                    damage.y as i32,
                    damage.w as i32,
                    damage.h as i32,
                );
                if !rect.is_empty() {
                    regions.push(rect);
                }
            }
        }
        Some(regions)
    }

    /// Whether a caret blink flip still has to reach the display (Optics
    /// ADR-0151).
    ///
    /// This is the caret's *only* paint signal. It is true for exactly the
    /// frames on which the phase optics-ui painted differs from the phase a
    /// presented snapshot put on screen, so a settled desktop with a focused
    /// text field alternates between "one frame owed" and "nothing owed" — not
    /// permanently true, which is what made every focused field an animation
    /// and cost a full composite per display interval.
    ///
    /// Read from the last [`Shell::prepare_frame`] build; the answer is only
    /// meaningful between that build and the next one.
    #[must_use]
    pub fn caret_flip_pending(&self) -> bool {
        self.caret.flip_pending
    }

    /// Whether optics-ui has a caret blink clock running (Optics ADR-0151).
    ///
    /// A level, and deliberately not a paint request: it says the loop must
    /// keep its low idle tick alive, because optics-ui advances the blink phase by
    /// the frame delta inside a build. Exposed for the loop's diagnostics and
    /// for tests; the pacing hint itself is folded into
    /// [`Self::next_animation_deadline`].
    #[must_use]
    pub fn caret_clock_live(&self) -> bool {
        self.caret.clock_live
    }

    /// Whether any component that would participate in the next chrome pass
    /// has visible output. Direct scanout is safe only when this is false.
    pub fn requires_composition(&self) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .any(|component| component.requires_composition())
    }

    /// Whether any participating chrome component can touch pixels inside `area`
    /// (in physical pixels). When false, the compositor skips the chrome work
    /// entirely for an otherwise-localized client repaint
    /// (ADR-0210, `[INV-ARCH-102]`).
    ///
    /// The test is the chrome's *own* union footprint, not a per-edge band
    /// guess. Persistent chrome is not guaranteed to occupy an edge strip: the
    /// HUD floats inside the top band, and a dock can sit on any of four edges,
    /// so a test that only compared `area.y` against a top and bottom threshold
    /// answered "no chrome here" for a left or right dock and clipped its pixels
    /// away. Testing the real footprint keeps the answer correct on every dock
    /// position and needs no `reserved` arithmetic in physical space.
    pub fn chrome_intersects_render_area(
        &self,
        area: optics_gfx::CanvasRenderArea,
        scale: f32,
        logical_size: (u32, u32),
    ) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        let immersive_active = self.immersive_elsewhere
            || self
                .components
                .iter()
                .any(|c| c.pivot_active() || c.sheet_active() || c.overview_active());
        if modal_active
            || window_switcher_active
            || exclusive_presentation_active
            || immersive_active
        {
            return true;
        }
        // Any chrome that is not a persistent decoration owns arbitrary pixels
        // while it is visible: it cannot be bounded by an edge strip, so it
        // disqualifies the elision outright.
        if self
            .components
            .iter()
            .any(|c| !c.persistent_decoration() && c.requires_composition())
        {
            return true;
        }
        let Some(footprint) = self.persistent_chrome_footprint(scale, logical_size) else {
            // No persistent chrome is visible this frame, so no chrome pixel can
            // be inside the render area.
            return false;
        };
        // `footprint` is `(x0, y0, x1, y1)` in physical pixels; the render area
        // is in physical pixels too but carried as floats. Compare in one
        // domain: widening the footprint to `f32` is exact for any coordinate a
        // framebuffer can hold, whereas truncating the area would make a
        // half-pixel overlap read as a miss and clip the chrome pixel away.
        let (x0, y0, x1, y1) = footprint;
        let (x0, y0, x1, y1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
        area.x < x1 && area.x + area.width > x0 && area.y < y1 && area.y + area.height > y0
    }

    /// Union of every visible persistent decoration's footprint, in physical
    /// pixels, as `(x0, y0, x1, y1)`. `None` when no persistent decoration is
    /// currently visible.
    ///
    /// The full footprint includes stationary paint and shadow fringes.
    fn persistent_chrome_footprint(
        &self,
        scale: f32,
        logical_size: (u32, u32),
    ) -> Option<(i32, i32, i32, i32)> {
        let display = (logical_size.0 as f32, logical_size.1 as f32);
        let mut union: Option<(i32, i32, i32, i32)> = None;
        for component in &self.components {
            if !component.persistent_decoration() || !component.requires_composition() {
                continue;
            }
            let Some(component_regions) = component.painted_regions(&self.windows, display) else {
                continue;
            };
            for region in component_regions {
                let x0 = region.x.floor() as i32;
                let y0 = region.y.floor() as i32;
                let x1 = (region.x + region.w).ceil() as i32;
                let y1 = (region.y + region.h).ceil() as i32;
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                union = Some(match union {
                    None => (x0, y0, x1, y1),
                    Some((ax0, ay0, ax1, ay1)) => {
                        (ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1))
                    }
                });
            }
        }
        let bounds = union?;
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        Some((
            (bounds.0 as f32 * s).floor() as i32,
            (bounds.1 as f32 * s).floor() as i32,
            (bounds.2 as f32 * s).ceil() as i32,
            (bounds.3 as f32 * s).ceil() as i32,
        ))
    }

    /// Return the precise compositor-owned work that would affect the next
    /// output frame.  Direct-scanout policy consumes this instead of treating
    /// registered components, dormant animations, or a non-zero blur setting
    /// as global blockers.
    pub fn composition_requirements(&self, _display: (f32, f32)) -> CompositionRequirements {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        let mut requirements = CompositionRequirements::default();
        for component in self.components.iter().filter(|component| {
            participates_in_shell_pass(
                component.as_ref(),
                self.screenshot_freeze,
                modal_active,
                window_switcher_active,
                exclusive_presentation_active,
            )
        }) {
            if component.requires_composition() {
                requirements.visible_pixels = true;
                requirements.blocker.get_or_insert(component.chrome_name());
                requirements.blocker_count += 1;
            }
        }
        requirements
    }

    /// Transient (non-persistent-decoration) components that claim visible
    /// pixels. In the idle state, before any user interaction, this must be
    /// empty: a non-empty answer means some component would veto direct
    /// scanout for the whole session. The runtime checks it once after
    /// registering chrome, and the regression tests pin it.
    pub fn idle_composition_violations(&self) -> Vec<&'static str> {
        self.components
            .iter()
            .filter(|component| !component.persistent_decoration())
            .filter(|component| component.requires_composition())
            .map(|component| component.chrome_name())
            .collect()
    }

    /// The nearest compositor-owned wakeup that is *not* an animation: a timed
    /// visual change (a toast leaving its window), or the caret blink's idle
    /// tick, that produce no queue event and must not pump frames meanwhile.
    /// `None` when nothing needs one.
    ///
    /// The caret contributes here and **not** to [`Self::anim_pending`] (Optics
    /// ADR-0151). A blink is a phase optics-ui integrates from the frame delta, so a
    /// loop that stopped building could never reach the next flip and the caret
    /// would freeze mid-blink; but that is a reason to *tick*, not a reason to
    /// paint at the panel rate. The tick draws nothing — the frame a flip lands
    /// on is owed a paint through [`Self::caret_flip_pending`] and the damage
    /// list.
    pub fn next_animation_deadline(&self) -> Option<std::time::Duration> {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let window_switcher_active = self.window_switcher_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        let component_deadline = self
            .components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.screenshot_freeze,
                    modal_active,
                    window_switcher_active,
                    exclusive_presentation_active,
                )
            })
            .filter_map(|component| component.animation_deadline_in())
            .min();
        let caret_deadline = self
            .caret_tick_at
            .map(|at| at.saturating_duration_since(std::time::Instant::now()));
        match (component_deadline, caret_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether the screen annotation glass is active (`Editing` or `Pinned`,
    /// ADR-0316).
    pub fn annotation_active(&self) -> bool {
        self.components.iter().any(|c| c.annotation_active())
    }

    /// Combined stroke revision across registered annotation components,
    /// bumped on every stroke mutation (draw, undo, redo, clear, destroy).
    pub fn annotation_revision(&self) -> u64 {
        self.components
            .iter()
            .fold(0u64, |acc, c| acc.wrapping_add(c.annotation_revision()))
    }

    /// Vector strokes currently visible on the screen annotation glass for
    /// compositor-native path rendering (ADR-0316).
    pub fn annotation_strokes(&self) -> Vec<crate::AnnotationStroke> {
        self.components
            .iter()
            .flat_map(|c| c.annotation_strokes())
            .collect()
    }
}
