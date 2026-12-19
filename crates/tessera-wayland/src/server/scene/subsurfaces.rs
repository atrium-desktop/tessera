use super::*;

impl Server {
    /// Mapped subsurfaces backed by shm whose `place_below` was the most
    /// recent stacking request — these render *under* their parent toplevel.
    /// Nested subsurface chains are walked recursively: each entry carries
    /// its compositor-space draw origin, and the whole subtree of a
    /// below-child renders here, in render order.
    pub fn subsurface_frames_below(&self) -> Vec<SurfacePixels<'_>> {
        self.collect_subsurfaces_shm(false)
    }

    pub(super) fn subsurface_frames_below_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfacePixels<'_>> {
        self.collect_subsurfaces_shm_with(false, visible, occluded)
    }

    /// As [`subsurface_frames_below`](Self::subsurface_frames_below) for
    /// surfaces whose most recent stacking request was `place_above` (or the
    /// default). These render *over* their parent toplevel.
    pub fn subsurface_frames_above(&self) -> Vec<SurfacePixels<'_>> {
        self.collect_subsurfaces_shm(true)
    }

    pub(super) fn subsurface_frames_above_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfacePixels<'_>> {
        self.collect_subsurfaces_shm_with(true, visible, occluded)
    }

    /// Mapped dma-buf-backed subsurfaces below their parent.
    pub fn subsurface_dmabuf_frames_below(&self) -> Vec<SurfaceDmabuf> {
        self.collect_subsurfaces_dmabuf(false)
    }

    pub(super) fn subsurface_dmabuf_frames_below_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfaceDmabuf> {
        self.collect_subsurfaces_dmabuf_with(false, visible, occluded)
    }

    /// Mapped dma-buf-backed subsurfaces above their parent.
    pub fn subsurface_dmabuf_frames_above(&self) -> Vec<SurfaceDmabuf> {
        self.collect_subsurfaces_dmabuf(true)
    }

    pub(super) fn subsurface_dmabuf_frames_above_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfaceDmabuf> {
        self.collect_subsurfaces_dmabuf_with(true, visible, occluded)
    }

    pub fn interaction_domain_subsurface_frames_below(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfacePixels<'_>> {
        self.collect_interaction_domain_subsurfaces_shm(interaction_domain, false)
    }

    pub fn interaction_domain_subsurface_frames_above(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfacePixels<'_>> {
        self.collect_interaction_domain_subsurfaces_shm(interaction_domain, true)
    }

    pub fn interaction_domain_subsurface_dmabuf_frames_below(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfaceDmabuf> {
        self.collect_interaction_domain_subsurfaces_dmabuf(interaction_domain, false)
    }

    pub fn interaction_domain_subsurface_dmabuf_frames_above(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfaceDmabuf> {
        self.collect_interaction_domain_subsurfaces_dmabuf(interaction_domain, true)
    }

    pub(crate) fn collect_interaction_domain_subsurfaces_shm(
        &self,
        interaction_domain: InteractionDomainId,
        want_above: bool,
    ) -> Vec<SurfacePixels<'_>> {
        if self.state.session_lock_phase.is_active()
            || self.interaction_domain_output(interaction_domain).is_none()
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        for role_pointer in self.state.live_surfaces() {
            let role_surface = unsafe { &*role_pointer };
            if role_surface.children.is_empty()
                || !role_surface.mapped
                || (role_surface.xdg_toplevel.is_null() && role_surface.xdg_popup.is_null())
            {
                continue;
            }
            let root = unsafe { surface_root_toplevel(role_pointer) };
            if root.is_null() {
                continue;
            }
            let root_surface = unsafe { &*root };
            if !root_surface.mapped
                || root_surface.window.minimized
                || !self
                    .state
                    .authority
                    .interaction_domain_observes_window(interaction_domain, root_surface.window.id)
            {
                continue;
            }
            for &child_ptr in &role_surface.children {
                if child_ptr.is_null() {
                    continue;
                }
                let child = unsafe { &*child_ptr };
                if child.subsurface_above_parent == want_above {
                    self.collect_interaction_domain_subtree_shm(
                        child,
                        root,
                        interaction_domain,
                        root_surface.window.id,
                        &mut out,
                        0,
                    );
                }
            }
        }
        out
    }

    pub(crate) fn collect_interaction_domain_subtree_shm<'a>(
        &'a self,
        surface: &'a SurfaceRec,
        root: *mut SurfaceRec,
        interaction_domain: InteractionDomainId,
        window: tessera_desktop::window::WindowId,
        out: &mut Vec<SurfacePixels<'a>>,
        depth: u32,
    ) {
        if !surface.mapped || depth >= 32 {
            return;
        }
        for &child_ptr in &surface.children {
            if !child_ptr.is_null() && unsafe { !(*child_ptr).subsurface_above_parent } {
                self.collect_interaction_domain_subtree_shm(
                    unsafe { &*child_ptr },
                    root,
                    interaction_domain,
                    window,
                    out,
                    depth + 1,
                );
            }
        }
        if !surface.content_is_dmabuf
            && !surface.pixels.is_empty()
            && let Some(geometry) =
                self.interaction_domain_surface_geometry(surface, root, interaction_domain)
        {
            out.push(SurfacePixels {
                window: Some(window),
                id: surface.resource as usize,
                width: surface.width,
                height: surface.height,
                generation: surface.generation,
                format_opaque: surface.shm_opaque,
                pixels: surface.pixels.view(),
                geometry,
                damage: &surface.committed_damage,
                damage_full: surface.committed_damage_full,
                opaque_region: surface.opaque_region.as_deref(),
                color: surface.image_description.clone(),
            });
        }
        for &child_ptr in &surface.children {
            if !child_ptr.is_null() && unsafe { (*child_ptr).subsurface_above_parent } {
                self.collect_interaction_domain_subtree_shm(
                    unsafe { &*child_ptr },
                    root,
                    interaction_domain,
                    window,
                    out,
                    depth + 1,
                );
            }
        }
    }

    pub(crate) fn collect_interaction_domain_subsurfaces_dmabuf(
        &self,
        interaction_domain: InteractionDomainId,
        want_above: bool,
    ) -> Vec<SurfaceDmabuf> {
        if self.state.session_lock_phase.is_active()
            || self.interaction_domain_output(interaction_domain).is_none()
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        for role_pointer in self.state.live_surfaces() {
            let role_surface = unsafe { &*role_pointer };
            if role_surface.children.is_empty()
                || !role_surface.mapped
                || (role_surface.xdg_toplevel.is_null() && role_surface.xdg_popup.is_null())
            {
                continue;
            }
            let root = unsafe { surface_root_toplevel(role_pointer) };
            if root.is_null() {
                continue;
            }
            let root_surface = unsafe { &*root };
            if !root_surface.mapped
                || root_surface.window.minimized
                || !self
                    .state
                    .authority
                    .interaction_domain_observes_window(interaction_domain, root_surface.window.id)
            {
                continue;
            }
            for &child_ptr in &role_surface.children {
                if child_ptr.is_null() {
                    continue;
                }
                let child = unsafe { &*child_ptr };
                if child.subsurface_above_parent == want_above {
                    self.collect_interaction_domain_subtree_dmabuf(
                        child,
                        root,
                        interaction_domain,
                        root_surface.window.id,
                        &mut out,
                        0,
                    );
                }
            }
        }
        out
    }

    pub(crate) fn collect_interaction_domain_subtree_dmabuf(
        &self,
        surface: &SurfaceRec,
        root: *mut SurfaceRec,
        interaction_domain: InteractionDomainId,
        window: tessera_desktop::window::WindowId,
        out: &mut Vec<SurfaceDmabuf>,
        depth: u32,
    ) {
        if !surface.mapped || depth >= 32 {
            return;
        }
        for &child_ptr in &surface.children {
            if !child_ptr.is_null() && unsafe { !(*child_ptr).subsurface_above_parent } {
                self.collect_interaction_domain_subtree_dmabuf(
                    unsafe { &*child_ptr },
                    root,
                    interaction_domain,
                    window,
                    out,
                    depth + 1,
                );
            }
        }
        if surface.content_is_dmabuf
            && let (Some(dmabuf), Some(geometry)) = (
                surface.dmabuf.as_ref(),
                self.interaction_domain_surface_geometry(surface, root, interaction_domain),
            )
        {
            out.push(SurfaceDmabuf {
                window: Some(window),
                id: surface.resource as usize,
                width: surface.width,
                height: surface.height,
                generation: surface.generation,
                damage: surface.committed_damage.clone(),
                damage_full: surface.committed_damage_full,
                opaque_region: surface.opaque_region.clone(),
                color: surface.image_description.clone(),
                buffer_id: dmabuf.buffer_id,
                fd: dmabuf.fd,
                drm_format: dmabuf.drm_format,
                modifier: dmabuf.modifier,
                offset: dmabuf.offset,
                stride: dmabuf.stride,
                extra_planes: dmabuf.extra_planes,
                acquire_fence: dmabuf.resolved_acquire_fence(),
                geometry,
                yuv_color: surface.color_representation.coefficients,
                presentation_hint: surface.presentation_hint,
            });
        }
        for &child_ptr in &surface.children {
            if !child_ptr.is_null() && unsafe { (*child_ptr).subsurface_above_parent } {
                self.collect_interaction_domain_subtree_dmabuf(
                    unsafe { &*child_ptr },
                    root,
                    interaction_domain,
                    window,
                    out,
                    depth + 1,
                );
            }
        }
    }

    pub(crate) fn collect_subsurfaces_shm(&self, want_above: bool) -> Vec<SurfacePixels<'_>> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        self.collect_subsurfaces_shm_with(want_above, &visible, &occluded)
    }

    pub(super) fn collect_subsurfaces_shm_with(
        &self,
        want_above: bool,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfacePixels<'_>> {
        let mut out = Vec::new();
        for role_pointer in self.state.live_surfaces() {
            let role_surface = unsafe { &*role_pointer };
            if role_surface.children.is_empty()
                || !role_surface.mapped
                || (role_surface.xdg_toplevel.is_null() && role_surface.xdg_popup.is_null())
            {
                continue;
            }
            let root = unsafe { surface_root_toplevel(role_pointer) };
            if root.is_null() {
                continue;
            }
            let root_surface = unsafe { &*root };
            if !root_surface.mapped
                || root_surface.window.minimized
                || !visible.contains(&root_surface.window.id)
                || occluded.contains(&root_surface.window.id)
                || !self.state.authority.interaction_domain_observes_window(
                    HUMAN_INTERACTION_DOMAIN,
                    root_surface.window.id,
                )
            {
                continue;
            }
            // ADR-0029: the toplevel's in-flight transition (and Show Desktop)
            // shifts and fades its whole subsurface tree together.
            let delta = self.root_render_delta(root_surface);
            let root_opacity = self.root_render_opacity(root_surface);
            let output_clip = self.root_output_clip(root_surface);
            for &child_ptr in &role_surface.children {
                if child_ptr.is_null() {
                    continue;
                }
                let child = unsafe { &*child_ptr };
                if child.subsurface_above_parent != want_above {
                    continue;
                }
                Self::collect_subtree_shm(
                    child,
                    &mut out,
                    delta,
                    root_opacity,
                    output_clip,
                    root_surface.window.id,
                    0,
                );
            }
        }
        out
    }

    /// Emit one subsurface subtree in render order: the below-children
    /// subtrees, the surface itself, then the above-children subtrees. A
    /// subsurface's descendants render relative to it, so the whole subtree
    /// of a below-child still renders under the root toplevel. An unmapped
    /// node hides its entire subtree, per `wl_subsurface` mapping rules.
    /// `delta` shifts every emitted origin by the root's in-flight geometry
    /// transition (ADR-0029); (0, 0) outside transitions. Workspace motion is
    /// applied later to the complete, independently clipped workspace page.
    pub(crate) fn collect_subtree_shm<'a>(
        s: &'a SurfaceRec,
        out: &mut Vec<SurfacePixels<'a>>,
        delta: (i32, i32),
        root_opacity: Option<f32>,
        output_clip: Option<tessera_primitives::Rect>,
        window: tessera_desktop::window::WindowId,
        depth: u32,
    ) {
        // The depth cap only breaks reference cycles defensively; children
        // are orphaned on destroy, so live child pointers are always valid.
        if !s.mapped || depth >= 32 {
            return;
        }
        for &child_ptr in &s.children {
            if child_ptr.is_null() {
                continue;
            }
            let child = unsafe { &*child_ptr };
            if !child.subsurface_above_parent {
                Self::collect_subtree_shm(
                    child,
                    out,
                    delta,
                    root_opacity,
                    output_clip,
                    window,
                    depth + 1,
                );
            }
        }
        if !s.content_is_dmabuf && !s.pixels.is_empty() {
            let origin = surface_draw_origin(s);
            let transition_opacity = effective_surface_opacity(root_opacity, s.alpha_multiplier);
            let opaque_region = if transition_opacity.is_some() {
                None
            } else {
                effective_opaque_region(s.opaque_region.as_deref(), s.alpha_multiplier)
            };
            out.push(SurfacePixels {
                window: Some(window),
                id: s.resource as usize,
                width: s.width,
                height: s.height,
                generation: s.generation,
                format_opaque: s.shm_opaque,
                pixels: s.pixels.view(),
                geometry: tessera_primitives::SurfaceGeometry {
                    position: tessera_primitives::Point {
                        x: origin.x + delta.0,
                        y: origin.y + delta.1,
                    },
                    transform: s.buffer_transform,
                    buffer_scale: s.buffer_scale,
                    viewport_src: s.viewport_src,
                    viewport_dst: s.viewport_dst,
                    transition_opacity,
                    output_clip,
                    ..Default::default()
                },
                damage: &s.committed_damage,
                damage_full: s.committed_damage_full,
                opaque_region,
                color: s.image_description.clone(),
            });
        }
        for &child_ptr in &s.children {
            if child_ptr.is_null() {
                continue;
            }
            let child = unsafe { &*child_ptr };
            if child.subsurface_above_parent {
                Self::collect_subtree_shm(
                    child,
                    out,
                    delta,
                    root_opacity,
                    output_clip,
                    window,
                    depth + 1,
                );
            }
        }
    }

    pub(crate) fn collect_subsurfaces_dmabuf(&self, want_above: bool) -> Vec<SurfaceDmabuf> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        self.collect_subsurfaces_dmabuf_with(want_above, &visible, &occluded)
    }

    pub(super) fn collect_subsurfaces_dmabuf_with(
        &self,
        want_above: bool,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfaceDmabuf> {
        let mut out = Vec::new();
        for role_pointer in self.state.live_surfaces() {
            let role_surface = unsafe { &*role_pointer };
            if role_surface.children.is_empty()
                || !role_surface.mapped
                || (role_surface.xdg_toplevel.is_null() && role_surface.xdg_popup.is_null())
            {
                continue;
            }
            let root = unsafe { surface_root_toplevel(role_pointer) };
            if root.is_null() {
                continue;
            }
            let root_surface = unsafe { &*root };
            if !root_surface.mapped
                || root_surface.window.minimized
                || !visible.contains(&root_surface.window.id)
                || occluded.contains(&root_surface.window.id)
                || !self.state.authority.interaction_domain_observes_window(
                    HUMAN_INTERACTION_DOMAIN,
                    root_surface.window.id,
                )
            {
                continue;
            }
            let delta = self.root_render_delta(root_surface);
            let root_opacity = self.root_render_opacity(root_surface);
            let output_clip = self.root_output_clip(root_surface);
            for &child_ptr in &role_surface.children {
                if child_ptr.is_null() {
                    continue;
                }
                let child = unsafe { &*child_ptr };
                if child.subsurface_above_parent != want_above {
                    continue;
                }
                Self::collect_subtree_dmabuf(
                    child,
                    &mut out,
                    delta,
                    root_opacity,
                    output_clip,
                    root_surface.window.id,
                    0,
                );
            }
        }
        out
    }

    /// The dma-buf half of [`Self::collect_subtree_shm`]: same render-order
    /// tree walk, emitting only dma-buf-backed surfaces.
    pub(crate) fn collect_subtree_dmabuf(
        s: &SurfaceRec,
        out: &mut Vec<SurfaceDmabuf>,
        delta: (i32, i32),
        root_opacity: Option<f32>,
        output_clip: Option<tessera_primitives::Rect>,
        window: tessera_desktop::window::WindowId,
        depth: u32,
    ) {
        if !s.mapped || depth >= 32 {
            return;
        }
        for &child_ptr in &s.children {
            if child_ptr.is_null() {
                continue;
            }
            let child = unsafe { &*child_ptr };
            if !child.subsurface_above_parent {
                Self::collect_subtree_dmabuf(
                    child,
                    out,
                    delta,
                    root_opacity,
                    output_clip,
                    window,
                    depth + 1,
                );
            }
        }
        if s.content_is_dmabuf
            && let Some(db) = s.dmabuf.as_ref()
        {
            let origin = surface_draw_origin(s);
            let transition_opacity = effective_surface_opacity(root_opacity, s.alpha_multiplier);
            let opaque_region = if transition_opacity.is_some() {
                None
            } else {
                effective_opaque_region(s.opaque_region.as_deref(), s.alpha_multiplier)
                    .map(|r| r.to_vec())
            };
            out.push(SurfaceDmabuf {
                window: Some(window),
                id: s.resource as usize,
                width: s.width,
                height: s.height,
                generation: s.generation,
                damage: s.committed_damage.clone(),
                damage_full: s.committed_damage_full,
                opaque_region,
                color: s.image_description.clone(),
                buffer_id: db.buffer_id,
                fd: db.fd,
                drm_format: db.drm_format,
                modifier: db.modifier,
                offset: db.offset,
                stride: db.stride,
                extra_planes: db.extra_planes,
                acquire_fence: db.resolved_acquire_fence(),
                geometry: tessera_primitives::SurfaceGeometry {
                    position: tessera_primitives::Point {
                        x: origin.x + delta.0,
                        y: origin.y + delta.1,
                    },
                    transform: s.buffer_transform,
                    buffer_scale: s.buffer_scale,
                    viewport_src: s.viewport_src,
                    viewport_dst: s.viewport_dst,
                    transition_opacity,
                    output_clip,
                    ..Default::default()
                },
                yuv_color: s.color_representation.coefficients,
                presentation_hint: s.presentation_hint,
            });
        }
        for &child_ptr in &s.children {
            if child_ptr.is_null() {
                continue;
            }
            let child = unsafe { &*child_ptr };
            if child.subsurface_above_parent {
                Self::collect_subtree_dmabuf(
                    child,
                    out,
                    delta,
                    root_opacity,
                    output_clip,
                    window,
                    depth + 1,
                );
            }
        }
    }
}
