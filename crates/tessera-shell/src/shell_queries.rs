use super::*;

impl Shell {
    /// Whether any registered component currently captures keyboard input.
    pub fn captures_keyboard(&self) -> bool {
        self.keyboard_owner().is_some()
    }

    fn keyboard_owner(&self) -> Option<usize> {
        let exclusivity = max_exclusivity(&self.components);
        self.components.iter().rposition(|component| {
            participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
                && component.captures_keyboard()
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

    /// Whether chrome owns pointer input at `(x, y)`.
    pub fn captures_pointer_at(&self, x: f32, y: f32, display: (f32, f32)) -> bool {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .any(|c| c.captures_pointer(x, y, display, &self.windows, &self.workspaces))
    }

    /// The output-logical rectangles where participating components take the
    /// pointer this frame: the shell panel's input region (ADR-0297).
    #[must_use]
    pub fn input_region(&self, display: (f32, f32)) -> Vec<optics_ui::Rect> {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .flat_map(|component| component.input_region(display, &self.windows, &self.workspaces))
            .collect()
    }

    /// The output-logical rectangles a pointer move to `(x, y)` can repaint, or
    /// `None` when that cannot be bounded.
    #[must_use]
    pub fn pointer_damage_regions(
        &self,
        x: f32,
        y: f32,
        display: (f32, f32),
    ) -> Option<Vec<tessera_primitives::Rect>> {
        let exclusivity = max_exclusivity(&self.components);
        let mut regions: Vec<tessera_primitives::Rect> = Vec::new();
        for component in self.components.iter().filter(|component| {
            participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
        }) {
            if !component.captures_pointer(x, y, display, &self.windows, &self.workspaces) {
                continue;
            }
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

    /// Cursor requested by the topmost chrome component at `(x, y)`, or `None`
    /// when the pointer belongs to a client.
    pub fn cursor_shape_at(&self, x: f32, y: f32, display: (f32, f32)) -> Option<CursorShape> {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .rev()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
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
    /// component, invalidating retained snapshots before old icon textures drop.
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

    /// Feed one resolved key event to every participating component.
    pub fn key_char(&mut self, kc: tessera_primitives::input::KeyChar) {
        self.dirty = true;
        let exclusivity = max_exclusivity(&self.components);
        let immersive_active = exclusivity >= ChromeExclusivity::Modal
            || self.immersive_elsewhere
            || self
                .components
                .iter()
                .any(|component| component.immersive_active());
        let dock_expanded = self.dock_expanded_elsewhere
            || self
                .components
                .iter()
                .any(|component| component.suppresses_edge_hot_zones());
        for component in &mut self.components {
            component.update(ChromeUpdate::ImmersiveActive(immersive_active));
            component.update(ChromeUpdate::DockExpanded(dock_expanded));
        }
        let freeze = self.aperture_freeze;
        let events = &mut self.events;
        for component in self.components.iter_mut() {
            if participates_in_shell_pass(component.as_ref(), freeze, exclusivity) {
                component.key_char(&kc, events);
            }
        }
    }

    /// The union of every component's [`Chrome::reserved`] edges.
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

    /// Whether any participating component has a multi-frame animation in flight.
    pub fn anim_pending(&self) -> bool {
        let exclusivity = max_exclusivity(&self.components);
        if self
            .components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .any(|c| c.anim_pending())
        {
            return true;
        }
        self.ui.anim_pending()
    }

    /// Whether any participating component owes a bounded damage-repair frame.
    #[must_use]
    pub fn damage_pending(&self) -> bool {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .any(|component| component.damage_pending())
    }

    /// The output-logical rectangles this frame's chrome scene repaints, or
    /// `None` when a participating component cannot state its footprint.
    pub fn chrome_damage_regions(
        &self,
        display: (f32, f32),
        scene_changed: bool,
    ) -> Option<Vec<tessera_primitives::Rect>> {
        self.component_regions(
            |component| scene_changed || component.anim_pending() || component.damage_pending(),
            |component| {
                let regions = component.damage_regions(&self.windows, display);
                log::trace!(target: "tessera::shell_frame",
                    "kind=damage component={} scene_changed={scene_changed} animating={} dirty={} regions={regions:?}",
                    component.chrome_name(), component.anim_pending(), component.damage_pending());
                regions
            },
        )
    }

    /// Conservative painted footprint before or after a scene membership change.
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
        let exclusivity = max_exclusivity(&self.components);
        let mut regions: Vec<tessera_primitives::Rect> = Vec::new();
        for component in self
            .components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .filter(|component| include(component.as_ref()))
        {
            for rect in footprint(component.as_ref())? {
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
        if self.pending_scene.is_some() {
            let mut buffer = [optics_ui::Rect::default(); UI_DAMAGE_CAPACITY];
            let count = self.ui.damage_rects(&mut buffer);
            for damage in buffer.iter().take(count) {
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

    /// Whether a caret blink flip still has to reach the display (Optics ADR-0151).
    #[must_use]
    pub fn caret_flip_pending(&self) -> bool {
        self.caret.flip_pending
    }

    /// Whether optics-ui has a caret blink clock running (Optics ADR-0151).
    #[must_use]
    pub fn caret_clock_live(&self) -> bool {
        self.caret.clock_live
    }

    /// Whether any participating component has visible output.
    pub fn requires_composition(&self) -> bool {
        self.composing_components().next().is_some()
    }

    /// Whether any currently visible participating surface draws from the host's
    /// icon cache.
    pub fn compositor_catalog_visible(&self) -> bool {
        self.composing_components()
            .any(|component| component.uses_app_catalog())
    }

    fn composing_components(&self) -> impl Iterator<Item = &dyn Chrome> {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .map(Box::as_ref)
            .filter(move |component| {
                participates_in_shell_pass(*component, self.aperture_freeze, exclusivity)
                    && component.requires_composition()
            })
    }

    /// Whether any participating chrome component can touch pixels inside `area`
    /// (in physical pixels) (ADR-0210, `[INV-ARCH-102]`).
    pub fn chrome_intersects_render_area(
        &self,
        area: optics_gfx::CanvasRenderArea,
        scale: f32,
        logical_size: (u32, u32),
    ) -> bool {
        let exclusivity = max_exclusivity(&self.components);
        let immersive_active =
            self.immersive_elsewhere || self.components.iter().any(|c| c.immersive_active());
        if exclusivity >= ChromeExclusivity::Modal || immersive_active {
            return true;
        }
        if self
            .components
            .iter()
            .any(|c| !c.persistent_decoration() && c.requires_composition())
        {
            return true;
        }
        let display = (logical_size.0 as f32, logical_size.1 as f32);
        let Some(regions) = self.painted_regions(display) else {
            return true;
        };
        if !scale.is_finite() || scale <= 0.0 {
            return true;
        }
        regions.iter().any(|rect| {
            let x0 = rect.origin.x as f32;
            let y0 = rect.origin.y as f32;
            let x1 = x0 + rect.size.w as f32;
            let y1 = y0 + rect.size.h as f32;
            area.x < (x1 * scale).ceil()
                && area.x + area.width > (x0 * scale).floor()
                && area.y < (y1 * scale).ceil()
                && area.y + area.height > (y0 * scale).floor()
        })
    }

    /// Return the precise chrome work that would affect the next output frame.
    pub fn composition_requirements(&self, _display: (f32, f32)) -> CompositionRequirements {
        let exclusivity = max_exclusivity(&self.components);
        let mut requirements = CompositionRequirements::default();
        for component in self.components.iter().filter(|component| {
            participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
        }) {
            if component.requires_composition() {
                requirements.visible_pixels = true;
                requirements.blocker.get_or_insert(component.chrome_name());
                requirements.blocker_count += 1;
            }
        }
        requirements
    }

    /// Transient (non-persistent-decoration) components that claim visible pixels.
    pub fn idle_composition_violations(&self) -> Vec<&'static str> {
        self.components
            .iter()
            .filter(|component| !component.persistent_decoration())
            .filter(|component| component.requires_composition())
            .map(|component| component.chrome_name())
            .collect()
    }

    /// The nearest host-owned non-animation wakeup (timed state change or caret tick).
    pub fn next_animation_deadline(&self) -> Option<std::time::Duration> {
        let exclusivity = max_exclusivity(&self.components);
        let component_deadline = self
            .components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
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
}
