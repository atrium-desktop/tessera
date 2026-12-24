mod presentation;
#[cfg(test)]
use presentation::presented_fields;
use presentation::{append_surface_tree_frame_order, surface_receives_output_frame_callback};
mod subsurfaces;
#[cfg(test)]
mod tests;

use crate::*;

/// Combine compositor transition opacity with client-declared
/// `wp_alpha_modifier_v1` multiplier. Returns `None` when the effective
/// opacity is 1.0 (fast unmodulated path).
pub(crate) fn effective_surface_opacity(
    transition_opacity: Option<f32>,
    alpha_multiplier: f32,
) -> Option<f32> {
    let alpha = if alpha_multiplier.is_finite() {
        alpha_multiplier.clamp(0.0, 1.0)
    } else {
        1.0
    };
    match transition_opacity {
        Some(t) => Some((t * alpha).clamp(0.0, 1.0)),
        None if (alpha - 1.0).abs() > f32::EPSILON => Some(alpha),
        None => None,
    }
}

/// A surface modulated by `wp_alpha_modifier_v1` (`alpha_multiplier < 1.0`)
/// is no longer opaque; suppress `opaque_region` so occlusion culling and
/// SRC-replace blits never treat it as opaque.
pub(crate) fn effective_opaque_region(
    region: Option<&[tessera_primitives::Rect]>,
    alpha_multiplier: f32,
) -> Option<&[tessera_primitives::Rect]> {
    if (alpha_multiplier.clamp(0.0, 1.0) - 1.0).abs() > f32::EPSILON {
        None
    } else {
        region
    }
}

/// Project a `SurfaceRec` + seat hotspot into a `ClientCursorSurface` snapshot
/// when the surface holds a mapped, non-empty SHM buffer.
pub(crate) fn client_cursor_surface_from_rec<'a>(
    surface: &'a SurfaceRec,
    hotspot: tessera_primitives::Point,
) -> Option<ClientCursorSurface<'a>> {
    if !surface.mapped || surface.content_is_dmabuf || surface.pixels.is_empty() {
        return None;
    }
    Some(ClientCursorSurface {
        id: surface.resource as usize,
        generation: surface.generation,
        width: surface.width,
        height: surface.height,
        pixels: &surface.pixels,
        hotspot,
        attach_offset: surface.attach_offset,
        buffer_scale: surface.buffer_scale,
        transform: surface.buffer_transform,
        viewport_src: surface.viewport_src,
        viewport_dst: surface.viewport_dst,
    })
}

/// Snapshot of the active human-seat client cursor surface (`wl_pointer.set_cursor`)
/// when backed by a mapped, non-empty SHM buffer.
#[derive(Clone, Copy)]
pub struct ClientCursorSurface<'a> {
    pub id: usize,
    pub generation: u64,
    pub width: i32,
    pub height: i32,
    pub pixels: &'a [u8],
    pub hotspot: tessera_primitives::Point,
    pub attach_offset: tessera_primitives::Point,
    pub buffer_scale: i32,
    pub transform: tessera_primitives::Transform,
    pub viewport_src: Option<tessera_primitives::Rect>,
    pub viewport_dst: Option<tessera_primitives::Size>,
}

/// What a frame actually put on the display, for presentation bookkeeping.
///
/// `wp_presentation_feedback.presented` and `[INV-ARCH-84]` require that a
/// surface be reported presented *only* from a frame that sampled it. Most
/// frames do not sample every surface: a cursor-plane-only commit redraws
/// nothing, and a no-damage cycle renders no frame at all. Making that
/// distinction a type rather than a `bool` keeps every call site honest —
/// "no frame reached the display" cannot be silently spelled the same way as
/// "this frame drew everything".
#[derive(Clone, Copy)]
pub enum PresentedSurfaces<'a> {
    /// The frame sampled exactly these surface ids. `drew_preview_sources`
    /// means it also drew surfaces outside them (vista thumbnails, the
    /// Reel's live cards, the workspace rail's miniatures), so the
    /// caller cannot enumerate the set and the conservative fallback applies.
    Sampled {
        ids: &'a [usize],
        drew_preview_sources: bool,
    },
    /// A frame reached the display and rendered the whole presentation-visible
    /// scene for this target, but the caller cannot enumerate which surface
    /// resource ids it drew (per-output offscreen stream capture).
    All,
    /// No frame reached the display in this cycle. Queued presentation
    /// feedback must stay queued — it resolves on the next frame that does
    /// sample the surface, or as `discarded` when the surface goes away.
    Nothing,
}

impl PresentedSurfaces<'_> {
    /// The explicitly sampled id set, or `None` when the fallback applies.
    pub(super) fn enumerated(&self) -> Option<(&[usize], bool)> {
        match self {
            Self::Sampled {
                ids,
                drew_preview_sources,
            } => Some((ids, *drew_preview_sources)),
            Self::All => Some((&[], true)),
            Self::Nothing => None,
        }
    }
}

/// Hidden surfaces retain a low-rate callback heartbeat so clients which use
/// frame callbacks for housekeeping do not stall forever.  The value mirrors
/// the established compositor practice of roughly one callback per second,
/// while leaving margin for a 1 s maintenance timer to arrive slightly early.
const BACKGROUND_FRAME_CALLBACK_INTERVAL_MS: u32 = 995;

pub(super) fn background_frame_callback_due(now_ms: u32, previous_ms: u32) -> bool {
    now_ms.wrapping_sub(previous_ms) >= BACKGROUND_FRAME_CALLBACK_INTERVAL_MS
}

/// The shared per-iteration desktop scene summary: the presentation-visible
/// window set, the occlusion verdicts, and the SHM/dma-buf frame lists
/// derived from them.
///
/// Produced by [`Server::desktop_frame_sets`] so the damage assessment, the
/// scanout planner, and the render pass reuse one visibility/occlusion
/// computation instead of each recomputing it (an O(windows × surfaces) walk
/// with per-window allocations) inside the same iteration.
pub struct DesktopFrameSets<'a> {
    /// Presentation-visible toplevel ids (see `Server::render_visible`).
    pub visible: std::collections::HashSet<tessera_desktop::window::WindowId>,
    /// Toplevel ids fully covered by opaque windows above them.
    pub occluded: std::collections::HashSet<tessera_desktop::window::WindowId>,
    /// Mapped physical-desktop SHM surfaces (unordered backing store).
    pub shm: Vec<SurfacePixels<'a>>,
    /// Mapped physical-desktop dma-buf surfaces (unordered backing store).
    pub dmabuf: Vec<SurfaceDmabuf>,
    /// Length of the toplevel/popup prefix, before subsurfaces are appended.
    pub toplevel_dmabuf_count: usize,
}

impl Server {
    /// The authoritative interaction-visible set: current-workspace
    /// toplevels on every output. Presentation may temporarily extend this
    /// through [`Self::render_visible`] during a workspace slide; input,
    /// focus, and chrome never do (ADR-0025).
    pub(crate) fn visible(&self) -> std::collections::HashSet<tessera_desktop::window::WindowId> {
        self.state
            .workspaces
            .visible_toplevels()
            .into_iter()
            .collect()
    }

    pub(super) fn root_render_delta(&self, root: &SurfaceRec) -> (i32, i32) {
        self.transition_render_rect(root)
            .map(|rect| {
                (
                    rect.origin.x - root.position.x,
                    rect.origin.y - root.position.y,
                )
            })
            .unwrap_or((0, 0))
    }

    /// Logical output clip rect for a root toplevel when displaced beyond its
    /// owning output (Show Desktop corner flight), preventing cross-monitor bleed.
    pub(crate) fn root_output_clip(&self, root: &SurfaceRec) -> Option<tessera_primitives::Rect> {
        let displaced = self
            .state
            .show_desktop
            .as_ref()?
            .contains(root.window.id, self.now_ms());
        displaced.then(|| self.state.output_rect_for_window(root.window.id))
    }

    /// Opacity shared by a root and its popups and subsurfaces, combining
    /// drag, window transitions and the Show Desktop fade.
    pub(crate) fn root_render_opacity(&self, root: &SurfaceRec) -> Option<f32> {
        if self.state.drag.is_none()
            && root.window.transition.is_none()
            && self.state.show_desktop.is_none()
        {
            return None;
        }
        let now = self.now_ms();
        let mut opacity: Option<f32> = None;
        let multiply = |acc: &mut Option<f32>, factor: f32| {
            let f = factor.clamp(0.0, 1.0);
            *acc = Some(acc.map_or(f, |prev| (prev * f).clamp(0.0, 1.0)));
        };
        if let Some(drag) = self.state.drag
            && !drag.attached_toplevel.is_null()
            && root.xdg_toplevel == drag.attached_toplevel
        {
            multiply(&mut opacity, 0.92);
        } else if let Some(t_alpha) = root.window.transition.and_then(|t| t.opacity_at(now)) {
            multiply(&mut opacity, t_alpha);
        }
        if let Some(sd_alpha) = self
            .state
            .show_desktop
            .as_ref()
            .and_then(|sd| sd.opacity_for(root.window.id, now))
        {
            multiply(&mut opacity, sd_alpha);
        }
        opacity
    }

    /// Toplevel ids whose complete surface tree is covered by opaque pixels in
    /// windows stacked above it. Opacity comes from committed Wayland opaque
    /// regions, alpha-free XRGB/XBGR DMA-BUF formats, or the existing
    /// fullscreen guarantee. Popups and subsurfaces participate on both sides
    /// so culling a root can never make one of its children disappear.
    pub(crate) fn occluded_window_ids(
        &self,
    ) -> std::collections::HashSet<tessera_desktop::window::WindowId> {
        let visible = self.visible();
        self.occluded_window_ids_with(&visible)
    }

    /// [`occluded_window_ids`](Self::occluded_window_ids) for callers that
    /// already hold the presentation-visible window set, so the walk is not
    /// recomputed per consumer.
    pub(crate) fn occluded_window_ids_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> std::collections::HashSet<tessera_desktop::window::WindowId> {
        // Occlusion is a physical-desktop optimization. While the session lock
        // or vista is active the renderer draws a different scene, and
        // excluding windows here would starve lock-screen compositing.
        if self.state.session_lock_phase.is_active() || self.workspace_slide_pending() {
            return std::collections::HashSet::new();
        }
        // During flight no moving window can occlude another. Once hidden,
        // cull entire trees (including popups extending beyond their parent)
        // from desktop passes while keeping preview sources available.
        if let Some(sd) = &self.state.show_desktop {
            if sd.is_animating_at(self.now_ms()) {
                return std::collections::HashSet::new();
            }
            if sd.active {
                return sd.windows.iter().map(|window| window.id).collect();
            }
        }
        // Resolve ownership once. A toplevel with no popup or subsurface
        // needs no child list. Live roots retain bottom-to-top scene order.
        let mut stacked = Vec::new();
        let mut children = std::collections::HashMap::new();
        for pointer in self.state.live_surfaces() {
            let surface = unsafe { &*pointer };
            if !surface.mapped {
                continue;
            }
            if !surface.xdg_toplevel.is_null() {
                if visible.contains(&surface.window.id) {
                    stacked.push(pointer);
                }
            } else {
                let root = unsafe { surface_root_toplevel(pointer) };
                if !root.is_null() {
                    children.entry(root).or_insert_with(Vec::new).push(pointer);
                }
            }
        }
        if stacked.len() < 2 {
            return std::collections::HashSet::new();
        }
        let mut occluded = std::collections::HashSet::new();
        let mut opaque_coverage: Vec<tessera_primitives::Rect> = Vec::new();
        for pointer in stacked.iter().rev() {
            let root = unsafe { &**pointer };
            if self.transition_render_rect(root).is_some() {
                continue;
            }
            let output = self.state.output_rect_for_window(root.window.id);

            let tree = std::iter::once(*pointer)
                .chain(children.get(pointer).into_iter().flatten().copied());
            let mut painted = tree
                .clone()
                .filter_map(|pointer| {
                    let surface = unsafe { &*pointer };
                    intersect_rect(
                        tessera_primitives::Rect {
                            origin: surface_draw_origin(surface),
                            size: surface_logical_size(surface),
                        },
                        output,
                    )
                })
                .peekable();
            if painted.peek().is_some()
                && painted.all(|rect| rect.fully_covered_by(&opaque_coverage))
            {
                occluded.insert(root.window.id);
                continue;
            }

            let root_opacity = self.root_render_opacity(root);
            for surface in tree {
                let surface = unsafe { &*surface };
                if effective_surface_opacity(root_opacity, surface.alpha_multiplier).is_some() {
                    continue;
                }
                let presentation = surface_presentation(surface);
                let surface_rect = presentation.logical_rect();
                if presentation.format_opaque {
                    if let Some(rect) = intersect_rect(surface_rect, output) {
                        opaque_coverage.push(rect);
                    }
                    continue;
                }
                let origin = surface_draw_origin(surface);
                for local in surface.opaque_region.iter().flatten() {
                    let translated = tessera_primitives::Rect::new(
                        origin.x.saturating_add(local.origin.x),
                        origin.y.saturating_add(local.origin.y),
                        local.size.w,
                        local.size.h,
                    );
                    if let Some(rect) = intersect_rect(translated, surface_rect)
                        .and_then(|rect| intersect_rect(rect, output))
                    {
                        opaque_coverage.push(rect);
                    }
                }
            }
        }
        occluded
    }

    /// Every mapped client surface id in physical-desktop paint order.
    ///
    /// Each toplevel is emitted as an indivisible stacking unit: its
    /// below-parent subsurface trees, the toplevel, its above-parent trees,
    /// then its popup surface trees. Toplevel units remain in desktop z-order.
    /// Consumers must use this order to interleave both shm and dma-buf
    /// frames; global backing-type or subsurface passes break window
    /// occlusion.
    pub fn client_surface_frame_order(&self) -> Vec<usize> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        self.client_surface_frame_order_for_interaction_domain(
            HUMAN_INTERACTION_DOMAIN,
            Some(&visible),
            Some(&occluded),
        )
    }

    /// [`client_surface_frame_order`](Self::client_surface_frame_order) for
    /// callers that already computed the visibility/occlusion snapshot
    /// (see [`desktop_frame_sets`](Self::desktop_frame_sets)).
    pub fn client_surface_frame_order_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<usize> {
        self.client_surface_frame_order_for_interaction_domain(
            HUMAN_INTERACTION_DOMAIN,
            Some(visible),
            Some(occluded),
        )
    }

    /// Every presentation-visible client surface id in paint order, including
    /// windows fully covered on the physical desktop. Offscreen consumers such
    /// as live window previews must not inherit physical-output occlusion: a
    /// covered window still needs pixels when remapped into its own card.
    pub fn client_preview_surface_frame_order(&self) -> Vec<usize> {
        let visible = self.render_visible();
        self.client_surface_frame_order_for_interaction_domain(
            HUMAN_INTERACTION_DOMAIN,
            Some(&visible),
            None,
        )
    }

    /// Every mapped client surface id in paint order for a directed Interaction Domain.
    pub fn interaction_domain_client_surface_frame_order(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<usize> {
        if self.state.session_lock_phase.is_active()
            || self.interaction_domain_output(interaction_domain).is_none()
        {
            return Vec::new();
        }
        self.client_surface_frame_order_for_interaction_domain(interaction_domain, None, None)
    }

    pub(super) fn client_surface_frame_order_for_interaction_domain(
        &self,
        interaction_domain: InteractionDomainId,
        visible: Option<&std::collections::HashSet<tessera_desktop::window::WindowId>>,
        occluded: Option<&std::collections::HashSet<tessera_desktop::window::WindowId>>,
    ) -> Vec<usize> {
        let roots = self
            .state
            .live_surfaces()
            .filter(|pointer| unsafe {
                let surface = &**pointer;
                surface.mapped
                    && !surface.xdg_toplevel.is_null()
                    && visible.is_none_or(|visible| visible.contains(&surface.window.id))
                    && occluded.is_none_or(|occluded| !occluded.contains(&surface.window.id))
                    && self
                        .state
                        .authority
                        .interaction_domain_observes_window(interaction_domain, surface.window.id)
            })
            .collect::<Vec<_>>();
        let popups = self
            .state
            .live_surfaces()
            .filter(|pointer| unsafe {
                let surface = &**pointer;
                surface.mapped && !surface.xdg_popup.is_null()
            })
            .collect::<Vec<_>>();

        let mut order = Vec::new();
        for root in roots {
            unsafe {
                append_surface_tree_frame_order(root, &mut order, 0);
            }
            // xdg-popups are separate xdg surface trees rather than
            // wl_subsurfaces. Keep every popup with its owning toplevel so a
            // popup from a lower window cannot escape above a higher window.
            for popup in &popups {
                if unsafe { surface_root_toplevel(*popup) == root } {
                    unsafe {
                        append_surface_tree_frame_order(*popup, &mut order, 0);
                    }
                }
            }
        }
        order
    }

    /// Mapped xdg-toplevel and xdg-popup surfaces backed by shm (CPU pixels).
    pub fn toplevel_frames(&self) -> Vec<SurfacePixels<'_>> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        self.toplevel_frames_with(&visible, &occluded)
    }

    /// The genie warp for a root toplevel mid minimize/restore flight, if its
    /// transition carries the genie minimize effect (ADR-0029). Restores play
    /// the deformation in reverse; the direction comes from the minimized
    /// flag, which the restore path clears before recording its transition.
    pub(super) fn minimize_warp(&self, s: &SurfaceRec) -> Option<tessera_primitives::MinimizeWarp> {
        if s.xdg_toplevel.is_null() {
            return None;
        }
        let transition = s.window.transition?;
        let (style, target) = match transition.effect? {
            tessera_desktop::transition::TransitionEffect::Minimize { style, target } => {
                (style, target)
            }
            // Open/close fades carry no genie deformation.
            tessera_desktop::transition::TransitionEffect::Open
            | tessera_desktop::transition::TransitionEffect::Close => return None,
        };
        if style != tessera_desktop::dock::MinimizeAnimationStyle::Genie {
            return None;
        }
        let t = transition.progress_at(self.state.now_ms())?;
        let progress = if s.window.minimized { t } else { 1.0 - t };
        Some(tessera_primitives::MinimizeWarp { progress, target })
    }

    pub(super) fn toplevel_frames_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfacePixels<'_>> {
        self.state
            .surfaces
            .iter()
            .copied()
            .filter(|p| !p.is_null())
            .map(|p| unsafe { &*p })
            .filter(|s| {
                let root =
                    unsafe { surface_root_toplevel(*s as *const SurfaceRec as *mut SurfaceRec) };
                s.mapped
                    && (!s.xdg_toplevel.is_null() || !s.xdg_popup.is_null())
                    && !root.is_null()
                    && unsafe {
                        !(*root).window.minimized || self.transition_render_rect(&*root).is_some()
                    }
                    && !s.content_is_dmabuf
                    && !s.pixels.is_empty()
                    && visible.contains(unsafe { &(*root).window.id })
                    && !occluded.contains(unsafe { &(*root).window.id })
                    && self
                        .state
                        .authority
                        .interaction_domain_observes_window(HUMAN_INTERACTION_DOMAIN, unsafe {
                            (*root).window.id
                        })
            })
            .map(|s| {
                // ADR-0029: while a transition is in flight the frame renders
                // at the interpolated rect; the model stays at the target.
                // The origin delta carries the whole subsurface tree with it.
                let render_rect = self.transition_render_rect(s);
                let minimize_warp = self.minimize_warp(s);
                let root =
                    unsafe { surface_root_toplevel(s as *const SurfaceRec as *mut SurfaceRec) };
                let delta = if root.is_null() {
                    (0, 0)
                } else {
                    self.root_render_delta(unsafe { &*root })
                };
                let mut origin = surface_draw_origin(s);
                origin.x += delta.0;
                origin.y += delta.1;
                // ADR-0029 open/close fade & macOS Show Desktop translucency:
                // subsurfaces and popups inherit the root's presentation opacity.
                let root_opacity = if root.is_null() {
                    None
                } else {
                    self.root_render_opacity(unsafe { &*root })
                };
                let transition_opacity =
                    effective_surface_opacity(root_opacity, s.alpha_multiplier);
                let opaque_region = if transition_opacity.is_some() {
                    None
                } else {
                    effective_opaque_region(s.opaque_region.as_deref(), s.alpha_multiplier)
                };
                let output_clip = if root.is_null() {
                    None
                } else {
                    self.root_output_clip(unsafe { &*root })
                };
                SurfacePixels {
                    id: s.resource as usize,
                    window: if s.xdg_toplevel.is_null() {
                        let root =
                            unsafe { surface_root_toplevel(s as *const SurfaceRec as *mut _) };
                        if root.is_null() {
                            None
                        } else {
                            Some(unsafe { &*root }.window.id)
                        }
                    } else {
                        Some(s.window.id)
                    },
                    width: s.width,
                    height: s.height,
                    generation: s.generation,
                    format_opaque: s.shm_opaque,
                    pixels: s.pixels.view(),
                    geometry: tessera_primitives::SurfaceGeometry {
                        position: origin,
                        transform: s.buffer_transform,
                        buffer_scale: s.buffer_scale,
                        viewport_src: s.viewport_src,
                        viewport_dst: s.viewport_dst,
                        transition_size: render_rect.map(|r| r.size),
                        transition_opacity,
                        minimize_warp,
                        output_clip,
                        ..Default::default()
                    },
                    damage: &s.committed_damage,
                    damage_full: s.committed_damage_full,
                    opaque_region,
                    color: s.image_description.clone(),
                }
            })
            .collect()
    }

    /// Mapped xdg-toplevel surfaces backed by a dma-buf, for the renderer to
    /// import zero-copy. The `fd` is borrowed; the renderer duplicates it
    /// before gfx consumes the duplicate. The server keeps ownership until
    /// the backing buffer is replaced or destroyed.
    pub fn toplevel_dmabuf_frames(&self) -> Vec<SurfaceDmabuf> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        self.toplevel_dmabuf_frames_with(&visible, &occluded)
    }

    /// [`toplevel_dmabuf_frames`](Self::toplevel_dmabuf_frames) for callers
    /// that already computed the visibility/occlusion snapshot (see
    /// [`desktop_frame_sets`](Self::desktop_frame_sets)).
    pub fn toplevel_dmabuf_frames_with(
        &self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfaceDmabuf> {
        self.state
            .surfaces
            .iter()
            .copied()
            .filter(|p| !p.is_null())
            .map(|p| unsafe { &*p })
            .filter(|s| {
                let root =
                    unsafe { surface_root_toplevel(*s as *const SurfaceRec as *mut SurfaceRec) };
                s.mapped
                    && (!s.xdg_toplevel.is_null() || !s.xdg_popup.is_null())
                    && !root.is_null()
                    && unsafe {
                        !(*root).window.minimized || self.transition_render_rect(&*root).is_some()
                    }
                    && s.content_is_dmabuf
                    && s.dmabuf.is_some()
                    && visible.contains(unsafe { &(*root).window.id })
                    && !occluded.contains(unsafe { &(*root).window.id })
                    && self
                        .state
                        .authority
                        .interaction_domain_observes_window(HUMAN_INTERACTION_DOMAIN, unsafe {
                            (*root).window.id
                        })
            })
            .filter_map(|s| {
                let db = s.dmabuf.as_ref()?;
                let render_rect = self.transition_render_rect(s);
                let minimize_warp = self.minimize_warp(s);
                let root =
                    unsafe { surface_root_toplevel(s as *const SurfaceRec as *mut SurfaceRec) };
                let delta = if root.is_null() {
                    (0, 0)
                } else {
                    self.root_render_delta(unsafe { &*root })
                };
                let mut origin = surface_draw_origin(s);
                origin.x += delta.0;
                origin.y += delta.1;
                // ADR-0029 open/close fade & macOS Show Desktop translucency (see shm path).
                let root_opacity = if root.is_null() {
                    None
                } else {
                    self.root_render_opacity(unsafe { &*root })
                };
                let transition_opacity =
                    effective_surface_opacity(root_opacity, s.alpha_multiplier);
                let opaque_region = if transition_opacity.is_some() {
                    None
                } else {
                    effective_opaque_region(s.opaque_region.as_deref(), s.alpha_multiplier)
                        .map(|r| r.to_vec())
                };
                let output_clip = if root.is_null() {
                    None
                } else {
                    self.root_output_clip(unsafe { &*root })
                };
                Some(SurfaceDmabuf {
                    id: s.resource as usize,
                    window: if s.xdg_toplevel.is_null() {
                        let root =
                            unsafe { surface_root_toplevel(s as *const SurfaceRec as *mut _) };
                        if root.is_null() {
                            None
                        } else {
                            Some(unsafe { &*root }.window.id)
                        }
                    } else {
                        Some(s.window.id)
                    },
                    width: s.width,
                    height: s.height,
                    generation: s.generation,
                    damage: s.committed_damage.clone(),
                    damage_full: s.committed_damage_full,
                    buffer_id: db.buffer_id,
                    fd: db.fd,
                    drm_format: db.drm_format,
                    modifier: db.modifier,
                    offset: db.offset,
                    stride: db.stride,
                    extra_planes: db.extra_planes,
                    acquire_fence: db.resolved_acquire_fence(),
                    geometry: tessera_primitives::SurfaceGeometry {
                        position: origin,
                        transform: s.buffer_transform,
                        buffer_scale: s.buffer_scale,
                        viewport_src: s.viewport_src,
                        viewport_dst: s.viewport_dst,
                        transition_size: render_rect.map(|r| r.size),
                        transition_opacity,
                        minimize_warp,
                        output_clip,
                        ..Default::default()
                    },
                    opaque_region,
                    color: s.image_description.clone(),
                    yuv_color: s.color_representation.coefficients,
                    presentation_hint: s.presentation_hint,
                })
            })
            .collect()
    }

    /// Every live client surface ID plus in-flight closing ghost frames,
    /// covering all workspaces, previews, overlays, and the lock screen.
    ///
    /// The renderer's texture caches key surfaces by their `wl_resource`
    /// pointer (`SurfacePixels::id`), so the live set must report the same
    /// pointer — not the `SurfaceRec` address. Reporting the record pointer
    /// made every cached texture look dead each frame: the GC dropped all of
    /// them, and the next composite re-created every texture through
    /// `optics_gfx_image_create` (a full CPU→GPU copy per surface per frame, the
    /// dominant main-thread cost while dragging windows).
    pub fn live_surface_ids(&self) -> impl Iterator<Item = usize> + '_ {
        self.state
            .live_surfaces()
            // SAFETY: `live_surfaces` yields non-null records owned by this
            // single-threaded server for the duration of the iteration.
            .map(|p| unsafe { (*p).resource as usize })
            .chain(self.state.closing_frames.iter().map(|f| f.id))
    }

    /// All mapped physical-desktop client surfaces backed by shm.
    ///
    /// The returned vector is an unordered backing store. Composite it
    /// against [`client_surface_frame_order`](Self::client_surface_frame_order).
    pub fn client_surface_frames(&self) -> Vec<SurfacePixels<'_>> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        let mut frames = self.toplevel_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_frames_above_with(&visible, &occluded));
        frames
    }

    /// SHM client surfaces available to offscreen previews. This deliberately
    /// bypasses physical-output occlusion while retaining workspace visibility
    /// and minimize filtering.
    pub fn client_preview_surface_frames(&self) -> Vec<SurfacePixels<'_>> {
        let visible = self.render_visible();
        let occluded = std::collections::HashSet::new();
        let mut frames = self.toplevel_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_frames_above_with(&visible, &occluded));
        frames
    }

    /// All mapped physical-desktop client surfaces backed by dma-buf.
    ///
    /// The returned vector is an unordered backing store. Composite it
    /// against [`client_surface_frame_order`](Self::client_surface_frame_order).
    pub fn client_surface_dmabuf_frames(&self) -> Vec<SurfaceDmabuf> {
        let visible = self.render_visible();
        let occluded = self.occluded_window_ids();
        let mut frames = self.toplevel_dmabuf_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_dmabuf_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_dmabuf_frames_above_with(&visible, &occluded));
        frames
    }

    /// Presentation-visible toplevel ids scoped to physical outputs
    /// (`!output.kind.is_virtual()`, `[INV-ARCH-76]`, ADR-0186). Windows
    /// residing exclusively on a virtual extend output are excluded from the
    /// physical union framebuffer and `plan_primary_plane` so they never
    /// disqualify physical direct scanout.
    pub(crate) fn physical_render_visible(
        &self,
    ) -> std::collections::HashSet<tessera_desktop::window::WindowId> {
        let mut visible = self.render_visible();
        let has_virtual = self
            .state
            .output_infos
            .iter()
            .any(|output| output.kind.is_virtual());
        if !has_virtual {
            return visible;
        }
        let physical_rects: Vec<tessera_primitives::Rect> = self
            .state
            .output_infos
            .iter()
            .filter(|output| output.kind.is_physical())
            .map(|output| output.geometry.logical_rect())
            .collect();
        if physical_rects.is_empty() {
            return visible;
        }
        visible.retain(|&window_id| {
            let on_virtual_ws = human_output_connector_for_window(&self.state, window_id)
                .is_some_and(|connector| self.is_virtual_output(connector));
            if !on_virtual_ws {
                return true;
            }
            let rec = self.find_surface_by_window_id(window_id);
            if rec.is_null() {
                return false;
            }
            let win_rect = unsafe {
                let s = &*rec;
                self.transition_render_rect(s)
                    .unwrap_or(tessera_primitives::Rect {
                        origin: s.position,
                        size: if s.window.size.w > 0 && s.window.size.h > 0 {
                            s.window.size
                        } else {
                            surface_logical_size(s)
                        },
                    })
            };
            physical_rects
                .iter()
                .any(|phys| win_rect.intersect(*phys).is_some())
        });
        visible
    }

    /// Presentation-visible toplevel ids on one specific output `connector`
    /// (ADR-0186): windows on `connector`'s current workspace (plus any active
    /// workspace slide on `connector`) or intersecting `connector`'s logical
    /// rectangle.
    pub fn output_visible_windows(
        &self,
        connector: &str,
    ) -> std::collections::HashSet<tessera_desktop::window::WindowId> {
        let Some(output_info) = self
            .state
            .output_infos
            .iter()
            .find(|output| output.connector == connector)
        else {
            return std::collections::HashSet::new();
        };
        let output_rect = output_info.geometry.logical_rect();
        let mut visible = self.render_visible();
        visible.retain(|&window_id| {
            if human_output_connector_for_window(&self.state, window_id) == Some(connector) {
                return true;
            }
            let rec = self.find_surface_by_window_id(window_id);
            if rec.is_null() {
                return false;
            }
            let win_rect = unsafe {
                let s = &*rec;
                self.transition_render_rect(s)
                    .unwrap_or(tessera_primitives::Rect {
                        origin: s.position,
                        size: if s.window.size.w > 0 && s.window.size.h > 0 {
                            s.window.size
                        } else {
                            surface_logical_size(s)
                        },
                    })
            };
            win_rect.intersect(output_rect).is_some()
        });
        visible
    }

    /// Mapped SHM client surfaces visible on `connector`, for offscreen
    /// virtual-output streaming (ADR-0186).
    pub fn output_capture_frames(&self, connector: &str) -> Vec<SurfacePixels<'_>> {
        let visible = self.output_visible_windows(connector);
        let occluded = self.occluded_window_ids_with(&visible);
        let mut frames = self.toplevel_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_frames_above_with(&visible, &occluded));
        frames
    }

    /// Mapped DMA-BUF client surfaces visible on `connector`, for offscreen
    /// virtual-output streaming (ADR-0186).
    pub fn output_capture_dmabuf_frames(&self, connector: &str) -> Vec<SurfaceDmabuf> {
        let visible = self.output_visible_windows(connector);
        let occluded = self.occluded_window_ids_with(&visible);
        let mut frames = self.toplevel_dmabuf_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_dmabuf_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_dmabuf_frames_above_with(&visible, &occluded));
        frames
    }

    /// Paint order for client surfaces visible on `connector` (ADR-0186).
    pub fn output_capture_frame_order(&self, connector: &str) -> Vec<usize> {
        let visible = self.output_visible_windows(connector);
        let occluded = self.occluded_window_ids_with(&visible);
        self.client_surface_frame_order_with(&visible, &occluded)
    }

    /// Fire `wl_surface.frame` callbacks for surfaces visible on `connector`
    /// when a virtual-output stream renders a frame offscreen (ADR-0186).
    pub fn send_output_frame_callbacks(&mut self, connector: &str, time_ms: u32) -> usize {
        let visible = self.output_visible_windows(connector);
        self.send_offscreen_frame_callbacks(&visible, time_ms)
    }

    /// Mapped, non-minimized toplevel ids belonging to `workspace`, regardless
    /// of whether `workspace` is currently active on its output.
    pub fn workspace_visible_windows(
        &self,
        workspace: tessera_desktop::workspace::WorkspaceId,
    ) -> std::collections::HashSet<tessera_desktop::window::WindowId> {
        let Some(ws) = self.state.workspaces.workspace(workspace) else {
            return std::collections::HashSet::new();
        };
        ws.toplevels
            .iter()
            .copied()
            .filter(|&window_id| {
                let rec = self.find_surface_by_window_id(window_id);
                if rec.is_null() {
                    return false;
                }
                unsafe {
                    let s = &*rec;
                    s.mapped && !s.window.minimized
                }
            })
            .collect()
    }

    /// Connector name of the output owning `workspace`, if `workspace` exists.
    pub fn workspace_output_connector(
        &self,
        workspace: tessera_desktop::workspace::WorkspaceId,
    ) -> Option<String> {
        let ws = self.state.workspaces.workspace(workspace)?;
        self.state
            .workspaces
            .output(ws.output)
            .map(|output| output.connector.clone())
    }

    /// Whether `workspace` is currently the active workspace on its owning output.
    pub fn is_workspace_active(&self, workspace: tessera_desktop::workspace::WorkspaceId) -> bool {
        let Some(ws) = self.state.workspaces.workspace(workspace) else {
            return false;
        };
        self.state
            .workspaces
            .output(ws.output)
            .is_some_and(|output| output.workspaces.get(output.current) == Some(&workspace))
    }

    /// Mapped SHM client surfaces belonging to `workspace`, for offscreen
    /// workspace streaming.
    pub fn workspace_capture_frames(
        &self,
        workspace: tessera_desktop::workspace::WorkspaceId,
    ) -> Vec<SurfacePixels<'_>> {
        let visible = self.workspace_visible_windows(workspace);
        let occluded = self.occluded_window_ids_with(&visible);
        let mut frames = self.toplevel_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_frames_above_with(&visible, &occluded));
        frames
    }

    /// Mapped DMA-BUF client surfaces belonging to `workspace`, for offscreen
    /// workspace streaming.
    pub fn workspace_capture_dmabuf_frames(
        &self,
        workspace: tessera_desktop::workspace::WorkspaceId,
    ) -> Vec<SurfaceDmabuf> {
        let visible = self.workspace_visible_windows(workspace);
        let occluded = self.occluded_window_ids_with(&visible);
        let mut frames = self.toplevel_dmabuf_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_dmabuf_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_dmabuf_frames_above_with(&visible, &occluded));
        frames
    }

    /// Paint order for client surfaces belonging to `workspace`.
    pub fn workspace_capture_frame_order(
        &self,
        workspace: tessera_desktop::workspace::WorkspaceId,
    ) -> Vec<usize> {
        let visible = self.workspace_visible_windows(workspace);
        let occluded = self.occluded_window_ids_with(&visible);
        self.client_surface_frame_order_with(&visible, &occluded)
    }

    /// Fire `wl_surface.frame` callbacks for surfaces belonging to `workspace`
    /// when a workspace stream renders a frame offscreen.
    pub fn send_workspace_frame_callbacks(
        &mut self,
        workspace: tessera_desktop::workspace::WorkspaceId,
        time_ms: u32,
    ) -> usize {
        let visible = self.workspace_visible_windows(workspace);
        self.send_offscreen_frame_callbacks(&visible, time_ms)
    }

    fn send_offscreen_frame_callbacks(
        &mut self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        time_ms: u32,
    ) -> usize {
        if self.state.session_lock_phase.is_active() || visible.is_empty() {
            return 0;
        }
        let occluded = self.occluded_window_ids_with(visible);
        // A frame streamed offscreen still presents the surfaces it samples;
        // their presentation feedback completes with it (ADR-0122, ADR-0186).
        self.submit_presentation_feedback(
            visible,
            &occluded,
            PresentedSurfaces::All,
            None,
            &|_| None,
            None,
        );
        let transition_now_ms = self.now_ms();
        let mut sent = 0;
        for &p in &self.state.surfaces {
            if p.is_null() {
                continue;
            }
            let rec = unsafe { &mut *p };
            if !rec.mapped {
                continue;
            }
            let output_visible = unsafe {
                surface_receives_output_frame_callback(
                    p,
                    visible,
                    &occluded,
                    false,
                    transition_now_ms,
                )
            };
            if !output_visible {
                continue;
            }
            let pending_cb = std::mem::take(&mut rec.frame_callbacks);
            for cb in pending_cb {
                unsafe {
                    ffi::wl_resource_set_implementation(
                        cb,
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        None,
                    );
                    ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, time_ms);
                    ffi::wl_resource_destroy(cb);
                }
                sent += 1;
            }
        }
        if sent > 0 {
            unsafe { ffi::wl_display_flush_clients(self.state.display) };
        }
        sent
    }

    /// Both frame sets plus the occlusion verdicts in one pass.
    ///
    /// The damage assessment, scanout planner, and the render pass each need
    /// the SHM and dma-buf frame lists, and every one of those previously
    /// recomputed `render_visible()` + `occluded_window_ids()` from scratch —
    /// each an O(windows × surfaces) walk with per-window allocations, so a
    /// single presented frame paid for it roughly eight times while the
    /// surface table cannot change (all of this runs inside one iteration
    /// after `server.dispatch()`). This accessor computes the shared
    /// visibility/occlusion snapshot once and derives both lists from it.
    pub fn desktop_frame_sets(&self) -> DesktopFrameSets<'_> {
        let visible = self.physical_render_visible();
        let occluded = self.occluded_window_ids_with(&visible);
        let mut shm = self.toplevel_frames_with(&visible, &occluded);
        shm.extend(self.subsurface_frames_below_with(&visible, &occluded));
        shm.extend(self.subsurface_frames_above_with(&visible, &occluded));
        let mut dmabuf = self.toplevel_dmabuf_frames_with(&visible, &occluded);
        let toplevel_dmabuf_count = dmabuf.len();
        dmabuf.extend(self.subsurface_dmabuf_frames_below_with(&visible, &occluded));
        dmabuf.extend(self.subsurface_dmabuf_frames_above_with(&visible, &occluded));
        DesktopFrameSets {
            toplevel_dmabuf_count,
            visible,
            occluded,
            shm,
            dmabuf,
        }
    }

    /// DMA-BUF client surfaces available to offscreen previews, including
    /// windows culled from the physical desktop because they are fully covered.
    pub fn client_preview_surface_dmabuf_frames(&self) -> Vec<SurfaceDmabuf> {
        let visible = self.render_visible();
        let occluded = std::collections::HashSet::new();
        let mut frames = self.toplevel_dmabuf_frames_with(&visible, &occluded);
        frames.extend(self.subsurface_dmabuf_frames_below_with(&visible, &occluded));
        frames.extend(self.subsurface_dmabuf_frames_above_with(&visible, &occluded));
        frames
    }

    /// SHM client surfaces for an explicit preview window set. The vista's
    /// workspace rail draws live miniatures of workspaces other than the
    /// visible one, so unlike [`client_preview_surface_frames`](Self::client_preview_surface_frames)
    /// the caller supplies the window set instead of the presentation-visible
    /// one. Occlusion is still bypassed.
    pub fn client_preview_frames_for(
        &self,
        windows: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfacePixels<'_>> {
        let occluded = std::collections::HashSet::new();
        let mut frames = self.toplevel_frames_with(windows, &occluded);
        frames.extend(self.subsurface_frames_below_with(windows, &occluded));
        frames.extend(self.subsurface_frames_above_with(windows, &occluded));
        frames
    }

    /// DMA-BUF client surfaces for an explicit preview window set; see
    /// [`client_preview_frames_for`](Self::client_preview_frames_for).
    pub fn client_preview_dmabuf_frames_for(
        &self,
        windows: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<SurfaceDmabuf> {
        let occluded = std::collections::HashSet::new();
        let mut frames = self.toplevel_dmabuf_frames_with(windows, &occluded);
        frames.extend(self.subsurface_dmabuf_frames_below_with(windows, &occluded));
        frames.extend(self.subsurface_dmabuf_frames_above_with(windows, &occluded));
        frames
    }

    /// Paint order for an explicit preview window set; see
    /// [`client_preview_frames_for`](Self::client_preview_frames_for) and
    /// [`client_preview_surface_frame_order`](Self::client_preview_surface_frame_order).
    pub fn client_preview_frame_order_for(
        &self,
        windows: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    ) -> Vec<usize> {
        self.client_surface_frame_order_for_interaction_domain(
            HUMAN_INTERACTION_DOMAIN,
            Some(windows),
            None,
        )
    }

    /// SHM client surfaces of one window's complete surface tree for
    /// per-window content capture. Unlike the preview enumerations this keeps
    /// minimized, occluded, and foreign-workspace windows: their buffers stay
    /// live regardless of presentation, and authorization happened at the IPC
    /// layer. Geometry stays in compositor logical coordinates; the capture
    /// renderer translates the window origin to (0, 0), so popups extending
    /// past the toplevel bounds are clipped by the offscreen target.
    pub fn window_capture_frames(
        &self,
        window: tessera_desktop::window::WindowId,
    ) -> Vec<SurfacePixels<'_>> {
        let mut frames = self.window_capture_toplevel_frames(window);
        frames.extend(self.collect_window_capture_subsurfaces_shm(window, false));
        frames.extend(self.collect_window_capture_subsurfaces_shm(window, true));
        frames
    }

    /// DMA-BUF counterpart of
    /// [`window_capture_frames`](Self::window_capture_frames).
    pub fn window_capture_dmabuf_frames(
        &self,
        window: tessera_desktop::window::WindowId,
    ) -> Vec<SurfaceDmabuf> {
        let mut frames = self.window_capture_toplevel_dmabuf_frames(window);
        frames.extend(self.collect_window_capture_subsurfaces_dmabuf(window, false));
        frames.extend(self.collect_window_capture_subsurfaces_dmabuf(window, true));
        frames
    }

    /// Paint order for the window-capture frames: the target toplevel's
    /// surface tree plus its popup trees, with no presentation filtering.
    pub fn window_capture_frame_order(
        &self,
        window: tessera_desktop::window::WindowId,
    ) -> Vec<usize> {
        let roots = self
            .state
            .live_surfaces()
            .filter(|pointer| unsafe {
                let surface = &**pointer;
                surface.mapped && !surface.xdg_toplevel.is_null() && surface.window.id == window
            })
            .collect::<Vec<_>>();
        let popups = self
            .state
            .live_surfaces()
            .filter(|pointer| unsafe {
                let surface = &**pointer;
                surface.mapped && !surface.xdg_popup.is_null()
            })
            .collect::<Vec<_>>();
        let mut order = Vec::new();
        for root in roots {
            unsafe {
                append_surface_tree_frame_order(root, &mut order, 0);
            }
            // Keep every popup with its owning toplevel, exactly like the
            // physical-desktop order: parts outside the toplevel's logical
            // rectangle land outside the offscreen target and are clipped.
            for popup in &popups {
                if unsafe { surface_root_toplevel(*popup) == root } {
                    unsafe {
                        append_surface_tree_frame_order(*popup, &mut order, 0);
                    }
                }
            }
        }
        order
    }

    pub(super) fn window_capture_toplevel_frames(
        &self,
        window: tessera_desktop::window::WindowId,
    ) -> Vec<SurfacePixels<'_>> {
        self.state
            .live_surfaces()
            .map(|pointer| unsafe { &*pointer })
            .filter(|surface| {
                let root = unsafe {
                    surface_root_toplevel(*surface as *const SurfaceRec as *mut SurfaceRec)
                };
                surface.mapped
                    && (!surface.xdg_toplevel.is_null() || !surface.xdg_popup.is_null())
                    && !root.is_null()
                    && unsafe { (*root).window.id == window }
                    && !surface.content_is_dmabuf
                    && !surface.pixels.is_empty()
            })
            .map(|surface| SurfacePixels {
                id: surface.resource as usize,
                window: Some(window),
                width: surface.width,
                height: surface.height,
                generation: surface.generation,
                format_opaque: surface.shm_opaque,
                pixels: surface.pixels.view(),
                geometry: tessera_primitives::SurfaceGeometry {
                    position: surface_draw_origin(surface),
                    transform: surface.buffer_transform,
                    buffer_scale: surface.buffer_scale,
                    viewport_src: surface.viewport_src,
                    viewport_dst: surface.viewport_dst,
                    ..Default::default()
                },
                damage: &surface.committed_damage,
                damage_full: surface.committed_damage_full,
                opaque_region: surface.opaque_region.as_deref(),
                color: surface.image_description.clone(),
            })
            .collect()
    }

    pub(super) fn window_capture_toplevel_dmabuf_frames(
        &self,
        window: tessera_desktop::window::WindowId,
    ) -> Vec<SurfaceDmabuf> {
        self.state
            .live_surfaces()
            .map(|pointer| unsafe { &*pointer })
            .filter(|surface| {
                let root = unsafe {
                    surface_root_toplevel(*surface as *const SurfaceRec as *mut SurfaceRec)
                };
                surface.mapped
                    && (!surface.xdg_toplevel.is_null() || !surface.xdg_popup.is_null())
                    && !root.is_null()
                    && unsafe { (*root).window.id == window }
                    && surface.content_is_dmabuf
                    && surface.dmabuf.is_some()
            })
            .filter_map(|surface| {
                let dmabuf = surface.dmabuf.as_ref()?;
                Some(SurfaceDmabuf {
                    id: surface.resource as usize,
                    window: Some(window),
                    width: surface.width,
                    height: surface.height,
                    generation: surface.generation,
                    damage: surface.committed_damage.clone(),
                    damage_full: surface.committed_damage_full,
                    buffer_id: dmabuf.buffer_id,
                    fd: dmabuf.fd,
                    drm_format: dmabuf.drm_format,
                    modifier: dmabuf.modifier,
                    offset: dmabuf.offset,
                    stride: dmabuf.stride,
                    extra_planes: dmabuf.extra_planes,
                    acquire_fence: dmabuf.resolved_acquire_fence(),
                    geometry: tessera_primitives::SurfaceGeometry {
                        position: surface_draw_origin(surface),
                        transform: surface.buffer_transform,
                        buffer_scale: surface.buffer_scale,
                        viewport_src: surface.viewport_src,
                        viewport_dst: surface.viewport_dst,
                        ..Default::default()
                    },
                    opaque_region: surface.opaque_region.clone(),
                    color: surface.image_description.clone(),
                    yuv_color: surface.color_representation.coefficients,
                    presentation_hint: surface.presentation_hint,
                })
            })
            .collect()
    }

    pub(super) fn collect_window_capture_subsurfaces_shm(
        &self,
        window: tessera_desktop::window::WindowId,
        want_above: bool,
    ) -> Vec<SurfacePixels<'_>> {
        let mut out = Vec::new();
        for role_pointer in self.state.live_surfaces() {
            let role_surface = unsafe { &*role_pointer };
            if !role_surface.mapped
                || (role_surface.xdg_toplevel.is_null() && role_surface.xdg_popup.is_null())
            {
                continue;
            }
            let root = unsafe { surface_root_toplevel(role_pointer) };
            if root.is_null() {
                continue;
            }
            let root_surface = unsafe { &*root };
            if !root_surface.mapped || root_surface.window.id != window {
                continue;
            }
            for &child_ptr in &role_surface.children {
                if child_ptr.is_null() {
                    continue;
                }
                let child = unsafe { &*child_ptr };
                if child.subsurface_above_parent != want_above {
                    continue;
                }
                Self::collect_subtree_shm(child, &mut out, (0, 0), None, None, window, 0);
            }
        }
        out
    }

    pub(super) fn collect_window_capture_subsurfaces_dmabuf(
        &self,
        window: tessera_desktop::window::WindowId,
        want_above: bool,
    ) -> Vec<SurfaceDmabuf> {
        let mut out = Vec::new();
        for role_pointer in self.state.live_surfaces() {
            let role_surface = unsafe { &*role_pointer };
            if !role_surface.mapped
                || (role_surface.xdg_toplevel.is_null() && role_surface.xdg_popup.is_null())
            {
                continue;
            }
            let root = unsafe { surface_root_toplevel(role_pointer) };
            if root.is_null() {
                continue;
            }
            let root_surface = unsafe { &*root };
            if !root_surface.mapped || root_surface.window.id != window {
                continue;
            }
            for &child_ptr in &role_surface.children {
                if child_ptr.is_null() {
                    continue;
                }
                let child = unsafe { &*child_ptr };
                if child.subsurface_above_parent != want_above {
                    continue;
                }
                Self::collect_subtree_dmabuf(child, &mut out, (0, 0), None, None, window, 0);
            }
        }
        out
    }

    /// Directed offscreen scene for one interaction domain. Unlike the physical desktop,
    /// virtual interaction domains are independent of the user's currently visible
    /// workspace and use interaction domain-local placements on their virtual output.
    pub fn interaction_domain_toplevel_frames(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfacePixels<'_>> {
        if self.state.session_lock_phase.is_active()
            || self.interaction_domain_output(interaction_domain).is_none()
        {
            return Vec::new();
        }
        self.state
            .live_surfaces()
            .map(|pointer| unsafe { &*pointer })
            .filter_map(|surface| {
                let root = unsafe {
                    surface_root_toplevel(surface as *const SurfaceRec as *mut SurfaceRec)
                };
                if !surface.mapped
                    || (surface.xdg_toplevel.is_null() && surface.xdg_popup.is_null())
                    || root.is_null()
                    || unsafe { (*root).window.minimized }
                    || surface.content_is_dmabuf
                    || surface.pixels.is_empty()
                    || !self
                        .state
                        .authority
                        .interaction_domain_observes_window(interaction_domain, unsafe {
                            (*root).window.id
                        })
                {
                    return None;
                }
                Some(SurfacePixels {
                    id: surface.resource as usize,
                    window: Some(unsafe { (*root).window.id }),
                    width: surface.width,
                    height: surface.height,
                    generation: surface.generation,
                    format_opaque: surface.shm_opaque,
                    pixels: surface.pixels.view(),
                    geometry: self.interaction_domain_surface_geometry(
                        surface,
                        root,
                        interaction_domain,
                    )?,
                    damage: &surface.committed_damage,
                    damage_full: surface.committed_damage_full,
                    opaque_region: surface.opaque_region.as_deref(),
                    color: surface.image_description.clone(),
                })
            })
            .collect()
    }

    /// All mapped client surfaces backed by shm for one directed Interaction Domain.
    pub fn interaction_domain_client_surface_frames(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfacePixels<'_>> {
        let mut frames = self.interaction_domain_toplevel_frames(interaction_domain);
        frames.extend(self.interaction_domain_subsurface_frames_below(interaction_domain));
        frames.extend(self.interaction_domain_subsurface_frames_above(interaction_domain));
        frames
    }

    /// All mapped client surfaces backed by dma-buf for one directed Interaction Domain.
    pub fn interaction_domain_client_surface_dmabuf_frames(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfaceDmabuf> {
        let mut frames = self.interaction_domain_toplevel_dmabuf_frames(interaction_domain);
        frames.extend(self.interaction_domain_subsurface_dmabuf_frames_below(interaction_domain));
        frames.extend(self.interaction_domain_subsurface_dmabuf_frames_above(interaction_domain));
        frames
    }

    pub fn interaction_domain_toplevel_dmabuf_frames(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<SurfaceDmabuf> {
        if self.state.session_lock_phase.is_active()
            || self.interaction_domain_output(interaction_domain).is_none()
        {
            return Vec::new();
        }
        self.state
            .live_surfaces()
            .map(|pointer| unsafe { &*pointer })
            .filter_map(|surface| {
                let root = unsafe {
                    surface_root_toplevel(surface as *const SurfaceRec as *mut SurfaceRec)
                };
                if !surface.mapped
                    || (surface.xdg_toplevel.is_null() && surface.xdg_popup.is_null())
                    || root.is_null()
                    || unsafe { (*root).window.minimized }
                    || !surface.content_is_dmabuf
                    || !self
                        .state
                        .authority
                        .interaction_domain_observes_window(interaction_domain, unsafe {
                            (*root).window.id
                        })
                {
                    return None;
                }
                let dmabuf = surface.dmabuf.as_ref()?;
                Some(SurfaceDmabuf {
                    id: surface.resource as usize,
                    window: Some(unsafe { (*root).window.id }),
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
                    geometry: self.interaction_domain_surface_geometry(
                        surface,
                        root,
                        interaction_domain,
                    )?,
                    yuv_color: surface.color_representation.coefficients,
                    presentation_hint: surface.presentation_hint,
                })
            })
            .collect()
    }

    pub(crate) fn interaction_domain_surface_geometry(
        &self,
        surface: &SurfaceRec,
        root: *mut SurfaceRec,
        interaction_domain: InteractionDomainId,
    ) -> Option<tessera_primitives::SurfaceGeometry> {
        let root = unsafe { &*root };
        let placement = self
            .state
            .interaction_domain_placements
            .get(&(interaction_domain, root.window.id))?;
        let root_size = if root.window.size.w > 0 && root.window.size.h > 0 {
            root.window.size
        } else {
            surface_logical_size(root)
        };
        if root_size.w <= 0 || root_size.h <= 0 {
            return None;
        }
        let scale = (placement.size.w as f32 / root_size.w as f32)
            .min(placement.size.h as f32 / root_size.h as f32);
        let source_origin = surface_draw_origin(surface);
        let relative_x = source_origin.x - root.position.x;
        let relative_y = source_origin.y - root.position.y;
        let logical_size = surface_logical_size(surface);
        Some(tessera_primitives::SurfaceGeometry {
            position: tessera_primitives::Point {
                x: placement.origin.x + (relative_x as f32 * scale).round() as i32,
                y: placement.origin.y + (relative_y as f32 * scale).round() as i32,
            },
            transform: surface.buffer_transform,
            buffer_scale: surface.buffer_scale,
            viewport_src: surface.viewport_src,
            viewport_dst: surface.viewport_dst,
            transition_size: Some(tessera_primitives::Size {
                w: (logical_size.w as f32 * scale).round().max(1.0) as i32,
                h: (logical_size.h as f32 * scale).round().max(1.0) as i32,
            }),
            ..Default::default()
        })
    }

    /// Mapped session-lock surfaces backed by shm. The compositor renders
    /// these over an opaque fallback and never mixes them with normal clients.
    pub fn lock_frames(&self) -> Vec<SurfacePixels<'_>> {
        let mut frames = self
            .state
            .live_surfaces()
            .map(|surface| unsafe { &*surface })
            .filter(|surface| unsafe {
                extensions::is_active_session_lock_surface(
                    self.state.as_ref() as *const State as *mut State,
                    *surface as *const SurfaceRec as *mut SurfaceRec,
                )
            })
            .filter(|surface| {
                surface.mapped && !surface.content_is_dmabuf && !surface.pixels.is_empty()
            })
            .map(|surface| SurfacePixels {
                window: None,
                id: surface.resource as usize,
                width: surface.width,
                height: surface.height,
                generation: surface.generation,
                format_opaque: surface.shm_opaque,
                pixels: surface.pixels.view(),
                geometry: tessera_primitives::SurfaceGeometry {
                    position: surface.position,
                    transform: surface.buffer_transform,
                    buffer_scale: surface.buffer_scale,
                    viewport_src: surface.viewport_src,
                    viewport_dst: surface.viewport_dst,
                    ..Default::default()
                },
                damage: &surface.committed_damage,
                damage_full: surface.committed_damage_full,
                opaque_region: surface.opaque_region.as_deref(),
                color: surface.image_description.clone(),
            })
            .collect::<Vec<_>>();
        let cursor = self.state.cursor_surface;
        if !cursor.is_null()
            && unsafe {
                extensions::is_active_session_lock_client_resource(
                    self.state.as_ref() as *const State as *mut State,
                    cursor,
                )
            }
        {
            let surface = unsafe { ffi::wl_resource_get_user_data(cursor) as *mut SurfaceRec };
            if !surface.is_null() {
                let surface = unsafe { &*surface };
                if surface.mapped && !surface.content_is_dmabuf && !surface.pixels.is_empty() {
                    frames.push(SurfacePixels {
                        window: None,
                        id: surface.resource as usize,
                        width: surface.width,
                        height: surface.height,
                        generation: surface.generation,
                        format_opaque: surface.shm_opaque,
                        pixels: surface.pixels.view(),
                        geometry: tessera_primitives::SurfaceGeometry {
                            position: surface.position,
                            transform: surface.buffer_transform,
                            buffer_scale: surface.buffer_scale,
                            viewport_src: surface.viewport_src,
                            viewport_dst: surface.viewport_dst,
                            ..Default::default()
                        },
                        damage: &surface.committed_damage,
                        damage_full: surface.committed_damage_full,
                        opaque_region: surface.opaque_region.as_deref(),
                        color: surface.image_description.clone(),
                    });
                }
            }
        }
        frames
    }

    /// dma-buf variant of [`lock_frames`](Self::lock_frames).
    pub fn lock_dmabuf_frames(&self) -> Vec<SurfaceDmabuf> {
        let mut frames = self
            .state
            .live_surfaces()
            .map(|surface| unsafe { &*surface })
            .filter(|surface| unsafe {
                extensions::is_active_session_lock_surface(
                    self.state.as_ref() as *const State as *mut State,
                    *surface as *const SurfaceRec as *mut SurfaceRec,
                )
            })
            .filter(|surface| surface.mapped && surface.content_is_dmabuf)
            .filter_map(|surface| {
                let buffer = surface.dmabuf.as_ref()?;
                Some(SurfaceDmabuf {
                    window: None,
                    id: surface.resource as usize,
                    width: surface.width,
                    height: surface.height,
                    generation: surface.generation,
                    damage: surface.committed_damage.clone(),
                    damage_full: surface.committed_damage_full,
                    opaque_region: surface.opaque_region.clone(),
                    color: surface.image_description.clone(),
                    buffer_id: buffer.buffer_id,
                    fd: buffer.fd,
                    drm_format: buffer.drm_format,
                    modifier: buffer.modifier,
                    offset: buffer.offset,
                    stride: buffer.stride,
                    extra_planes: buffer.extra_planes,
                    acquire_fence: buffer.resolved_acquire_fence(),
                    geometry: tessera_primitives::SurfaceGeometry {
                        position: surface.position,
                        transform: surface.buffer_transform,
                        buffer_scale: surface.buffer_scale,
                        viewport_src: surface.viewport_src,
                        viewport_dst: surface.viewport_dst,
                        ..Default::default()
                    },
                    yuv_color: None,
                    presentation_hint: tessera_primitives::PresentationHint::Vsync,
                })
            })
            .collect::<Vec<_>>();
        let cursor = self.state.cursor_surface;
        if !cursor.is_null()
            && unsafe {
                extensions::is_active_session_lock_client_resource(
                    self.state.as_ref() as *const State as *mut State,
                    cursor,
                )
            }
        {
            let surface = unsafe { ffi::wl_resource_get_user_data(cursor) as *mut SurfaceRec };
            if !surface.is_null() {
                let surface = unsafe { &*surface };
                if surface.mapped
                    && surface.content_is_dmabuf
                    && let Some(buffer) = surface.dmabuf.as_ref()
                {
                    frames.push(SurfaceDmabuf {
                        window: None,
                        id: surface.resource as usize,
                        width: surface.width,
                        height: surface.height,
                        generation: surface.generation,
                        damage: surface.committed_damage.clone(),
                        damage_full: surface.committed_damage_full,
                        opaque_region: surface.opaque_region.clone(),
                        color: surface.image_description.clone(),
                        buffer_id: buffer.buffer_id,
                        fd: buffer.fd,
                        drm_format: buffer.drm_format,
                        modifier: buffer.modifier,
                        offset: buffer.offset,
                        stride: buffer.stride,
                        extra_planes: buffer.extra_planes,
                        acquire_fence: buffer.resolved_acquire_fence(),
                        geometry: tessera_primitives::SurfaceGeometry {
                            position: surface.position,
                            transform: surface.buffer_transform,
                            buffer_scale: surface.buffer_scale,
                            viewport_src: surface.viewport_src,
                            viewport_dst: surface.viewport_dst,
                            ..Default::default()
                        },
                        yuv_color: None,
                        presentation_hint: tessera_primitives::PresentationHint::Vsync,
                    });
                }
            }
        }
        frames
    }

    /// Active human-seat client cursor surface (`wl_pointer.set_cursor`) when
    /// backed by a mapped, non-empty SHM buffer.
    ///
    /// Used by the compositor runtime to offload eligible client cursors onto
    /// the KMS hardware cursor plane so fullscreen clients with custom cursors
    /// keep direct scanout and cursor-only fast-path updates.
    pub fn client_cursor_surface(&self) -> Option<ClientCursorSurface<'_>> {
        let resource = self.state.cursor_surface;
        if resource.is_null() {
            return None;
        }
        let rec = unsafe { ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec };
        if rec.is_null() {
            return None;
        }
        client_cursor_surface_from_rec(unsafe { &*rec }, self.state.cursor_hotspot)
    }

    /// Input-popup, drag-icon, and cursor role surfaces, composited above all
    /// client toplevels and subsurfaces in that order.
    pub fn overlay_frames(&self) -> Vec<SurfacePixels<'_>> {
        self.overlay_frames_with_cursor(true)
    }

    /// Label a live overlay from this scene without exporting resource addresses.
    pub fn overlay_role(&self, id: usize) -> &'static str {
        if self.state.cursor_surface as usize == id {
            "cursor"
        } else if self
            .state
            .drag
            .as_ref()
            .is_some_and(|drag| drag.icon as usize == id)
        {
            "drag-icon"
        } else {
            "input-popup"
        }
    }

    /// Overlay frames with optional client-cursor inclusion. Input-method
    /// popups and drag icons remain present when the cursor is excluded.
    pub fn overlay_frames_with_cursor(&self, include_cursor: bool) -> Vec<SurfacePixels<'_>> {
        self.overlay_frames_with_cursor_at(include_cursor, None)
    }

    /// Overlay frames with an optional logical cursor-position override.
    /// Screenshot capture uses the override sampled with its request so a
    /// later pointer event cannot move a client-provided cursor surface in
    /// the captured frame.
    pub fn overlay_frames_with_cursor_at(
        &self,
        include_cursor: bool,
        cursor_position: Option<(f32, f32)>,
    ) -> Vec<SurfacePixels<'_>> {
        let drag_icon = self
            .state
            .drag
            .as_ref()
            .map_or(std::ptr::null_mut(), |drag| drag.icon);
        let mut resources = unsafe {
            extensions::input_popup_resources(self.state.as_ref() as *const _ as *mut _, HUMAN_SEAT)
        };
        resources.push(drag_icon);
        if include_cursor {
            resources.push(self.state.cursor_surface);
        }
        resources
            .into_iter()
            .filter(|resource| !resource.is_null())
            .filter_map(|resource| {
                let rec = unsafe { ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec };
                if rec.is_null() {
                    return None;
                }
                let surface = unsafe { &*rec };
                if !surface.mapped || surface.content_is_dmabuf || surface.pixels.is_empty() {
                    return None;
                }
                let position = if resource == self.state.cursor_surface {
                    cursor_position
                        .map(|position| {
                            cursor_surface_position(
                                position,
                                self.state.cursor_hotspot,
                                surface.attach_offset,
                            )
                        })
                        .unwrap_or(surface.position)
                } else {
                    surface.position
                };
                Some(SurfacePixels {
                    window: None,
                    id: surface.resource as usize,
                    width: surface.width,
                    height: surface.height,
                    generation: surface.generation,
                    format_opaque: surface.shm_opaque,
                    pixels: surface.pixels.view(),
                    geometry: tessera_primitives::SurfaceGeometry {
                        position,
                        transform: surface.buffer_transform,
                        buffer_scale: surface.buffer_scale,
                        viewport_src: surface.viewport_src,
                        viewport_dst: surface.viewport_dst,
                        ..Default::default()
                    },
                    damage: &surface.committed_damage,
                    damage_full: surface.committed_damage_full,
                    opaque_region: surface.opaque_region.as_deref(),
                    color: surface.image_description.clone(),
                })
            })
            .collect()
    }

    /// dma-buf variant of [`overlay_frames`](Self::overlay_frames).
    pub fn overlay_dmabuf_frames(&self) -> Vec<SurfaceDmabuf> {
        self.overlay_dmabuf_frames_with_cursor(true)
    }

    /// dma-buf overlay frames with optional client-cursor inclusion.
    pub fn overlay_dmabuf_frames_with_cursor(&self, include_cursor: bool) -> Vec<SurfaceDmabuf> {
        self.overlay_dmabuf_frames_with_cursor_at(include_cursor, None)
    }

    /// dma-buf overlay frames with an optional logical cursor-position
    /// override. This is the dma-buf counterpart of
    /// [`Self::overlay_frames_with_cursor_at`].
    pub fn overlay_dmabuf_frames_with_cursor_at(
        &self,
        include_cursor: bool,
        cursor_position: Option<(f32, f32)>,
    ) -> Vec<SurfaceDmabuf> {
        let drag_icon = self
            .state
            .drag
            .as_ref()
            .map_or(std::ptr::null_mut(), |drag| drag.icon);
        let mut resources = unsafe {
            extensions::input_popup_resources(self.state.as_ref() as *const _ as *mut _, HUMAN_SEAT)
        };
        resources.push(drag_icon);
        if include_cursor {
            resources.push(self.state.cursor_surface);
        }
        resources
            .into_iter()
            .filter(|resource| !resource.is_null())
            .filter_map(|resource| {
                let rec = unsafe { ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec };
                if rec.is_null() {
                    return None;
                }
                let surface = unsafe { &*rec };
                if !surface.mapped || !surface.content_is_dmabuf {
                    return None;
                }
                let buffer = surface.dmabuf.as_ref()?;
                let position = if resource == self.state.cursor_surface {
                    cursor_position
                        .map(|position| {
                            cursor_surface_position(
                                position,
                                self.state.cursor_hotspot,
                                surface.attach_offset,
                            )
                        })
                        .unwrap_or(surface.position)
                } else {
                    surface.position
                };
                Some(SurfaceDmabuf {
                    window: None,
                    id: surface.resource as usize,
                    width: surface.width,
                    height: surface.height,
                    generation: surface.generation,
                    damage: surface.committed_damage.clone(),
                    damage_full: surface.committed_damage_full,
                    opaque_region: surface.opaque_region.clone(),
                    color: surface.image_description.clone(),
                    buffer_id: buffer.buffer_id,
                    fd: buffer.fd,
                    drm_format: buffer.drm_format,
                    modifier: buffer.modifier,
                    offset: buffer.offset,
                    stride: buffer.stride,
                    extra_planes: buffer.extra_planes,
                    acquire_fence: buffer.resolved_acquire_fence(),
                    geometry: tessera_primitives::SurfaceGeometry {
                        position,
                        transform: surface.buffer_transform,
                        buffer_scale: surface.buffer_scale,
                        viewport_src: surface.viewport_src,
                        viewport_dst: surface.viewport_dst,
                        ..Default::default()
                    },
                    yuv_color: surface.color_representation.coefficients,
                    presentation_hint: surface.presentation_hint,
                })
            })
            .collect()
    }
}

pub(super) fn cursor_surface_position(
    pointer: (f32, f32),
    hotspot: tessera_primitives::Point,
    attach_offset: tessera_primitives::Point,
) -> tessera_primitives::Point {
    tessera_primitives::Point {
        x: pointer.0.round() as i32 - hotspot.x + attach_offset.x,
        y: pointer.1.round() as i32 - hotspot.y + attach_offset.y,
    }
}

/// One role surface's committed shm content as a renderer frame placed at
/// `position`.
pub(crate) fn surface_pixels_at(
    surface: &SurfaceRec,
    position: tessera_primitives::Point,
) -> SurfacePixels<'_> {
    SurfacePixels {
        window: None,
        id: surface.resource as usize,
        width: surface.width,
        height: surface.height,
        generation: surface.generation,
        format_opaque: surface.shm_opaque,
        pixels: surface.pixels.view(),
        geometry: tessera_primitives::SurfaceGeometry {
            position,
            transform: surface.buffer_transform,
            buffer_scale: surface.buffer_scale,
            viewport_src: surface.viewport_src,
            viewport_dst: surface.viewport_dst,
            ..Default::default()
        },
        damage: &surface.committed_damage,
        damage_full: surface.committed_damage_full,
        opaque_region: surface.opaque_region.as_deref(),
        color: surface.image_description.clone(),
    }
}

/// One role surface's committed dma-buf as a renderer frame placed at
/// `position`, or `None` when it holds no dma-buf.
pub(crate) fn surface_dmabuf_at(
    surface: &SurfaceRec,
    position: tessera_primitives::Point,
) -> Option<SurfaceDmabuf> {
    let buffer = surface.dmabuf.as_ref()?;
    Some(SurfaceDmabuf {
        window: None,
        id: surface.resource as usize,
        width: surface.width,
        height: surface.height,
        generation: surface.generation,
        damage: surface.committed_damage.clone(),
        damage_full: surface.committed_damage_full,
        opaque_region: surface.opaque_region.clone(),
        color: surface.image_description.clone(),
        buffer_id: buffer.buffer_id,
        fd: buffer.fd,
        drm_format: buffer.drm_format,
        modifier: buffer.modifier,
        offset: buffer.offset,
        stride: buffer.stride,
        extra_planes: buffer.extra_planes,
        acquire_fence: buffer.resolved_acquire_fence(),
        geometry: tessera_primitives::SurfaceGeometry {
            position,
            transform: surface.buffer_transform,
            buffer_scale: surface.buffer_scale,
            viewport_src: surface.viewport_src,
            viewport_dst: surface.viewport_dst,
            ..Default::default()
        },
        yuv_color: None,
        presentation_hint: tessera_primitives::PresentationHint::Vsync,
    })
}
