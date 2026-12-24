use super::*;

// The damage *value layer* lives in `tessera-composite` (api tier): frame
// damage verdicts, the assessment split, the logical→physical mapping, and the
// `ClientDamageTracker` generation diff behind the narrow `SurfaceDamageFrame`
// seam. Per-image epoch history belongs to gfx, not to this layer. This module
// keeps only the composition-root orchestration: sampling the change signals
// spread across the server, shell, notifications, and wallpaper, and deciding
// what the current frame's delta is.
pub(super) use tessera_composite::presentation::{
    AssessedFrameDamage, ClientDamageTracker, DamageAssessment, FrameDamage, SplitClientDamage,
    SurfaceDamageFrame, logical_rects_to_frame, union_frame_damage,
};

fn as_damage_frame<F: SurfaceDamageFrame>(frame: &F) -> &dyn SurfaceDamageFrame {
    frame
}

/// Logical reach repainted around a window whose activation changed. It
/// must cover every shadow style's painted reach: activation changes the
/// shadow's alpha, and the change must reach Primary even when the window's
/// own pixels are scanned out on an overlay plane, whose in-place buffer
/// commits leave Primary undamaged (ADR-0269).
const FOCUS_CHANGE_DAMAGE_MARGIN: i32 = 48;

pub(super) fn decorated_window_bounds(
    rect: tessera_primitives::Rect,
    style: tessera_desktop::window::WindowShadowStyle,
) -> tessera_primitives::Rect {
    inflate_damage_rect(rect, style.reach().max(FOCUS_CHANGE_DAMAGE_MARGIN))
}

pub(super) fn isolated_window_bounds(
    previous: &[tessera_desktop::window::Window],
    current: &[tessera_desktop::window::Window],
) -> Option<Vec<tessera_primitives::Rect>> {
    // Unmap and map can land in one dispatch. With no surviving window
    // there is no stacking change outside the two decorated footprints.
    match (previous, current) {
        ([], [_]) | ([_], []) => {}
        ([old], [new]) if old.id != new.id => {}
        _ => return None,
    }
    previous
        .iter()
        .chain(current)
        .map(|window| {
            (!window.read_only
                && !window.modal
                && !window.suspended_by_modal
                && window.parent_id.is_none())
            .then_some(tessera_primitives::Rect {
                origin: window.position,
                size: window.size,
            })
        })
        .collect()
}

/// Primary damage for a focus change: the newly and previously activated
/// windows' rects inflated by [`FOCUS_CHANGE_DAMAGE_MARGIN`]. Returns the
/// rects plus the focused window to remember; no rects when focus is
/// unchanged.
fn focus_change_damage_rects(
    windows: &[tessera_desktop::window::Window],
    last_focused: Option<tessera_desktop::window::WindowId>,
) -> (
    Vec<tessera_primitives::Rect>,
    Option<tessera_desktop::window::WindowId>,
) {
    let focused = windows.iter().find(|window| window.state.activated);
    let focused_id = focused.map(|window| window.id);
    if focused_id == last_focused {
        return (Vec::new(), focused_id);
    }
    let previous = last_focused.and_then(|id| windows.iter().find(|window| window.id == id));
    let rects = focused
        .into_iter()
        .chain(previous)
        .map(|window| {
            inflate_damage_rect(
                tessera_primitives::Rect {
                    origin: window.position,
                    size: window.size,
                },
                FOCUS_CHANGE_DAMAGE_MARGIN,
            )
        })
        .collect();
    (rects, focused_id)
}

fn inflate_damage_rect(rect: tessera_primitives::Rect, margin: i32) -> tessera_primitives::Rect {
    if margin <= 0 {
        return rect;
    }
    tessera_primitives::Rect::new(
        rect.origin.x - margin,
        rect.origin.y - margin,
        rect.size.w + margin * 2,
        rect.size.h + margin * 2,
    )
}

fn software_cursor_swept_rect(
    cursor_position: (f32, f32),
    previous_physical: Option<(i32, i32)>,
    extent: f32,
    scale: f32,
    display: (f32, f32),
) -> tessera_primitives::Rect {
    let extent = extent.max(1.0);
    let swept = |position: (f32, f32)| {
        let x0 = (position.0 - extent).max(0.0).floor() as i32;
        let y0 = (position.1 - extent).max(0.0).floor() as i32;
        let x1 = (position.0 + extent).min(display.0).ceil() as i32;
        let y1 = (position.1 + extent).min(display.1).ceil() as i32;
        tessera_primitives::Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    };
    let mut rect = swept(cursor_position);
    if let Some(previous) = previous_physical {
        let logical = (
            previous.0 as f32 / scale.max(0.001),
            previous.1 as f32 / scale.max(0.001),
        );
        rect = rect.union(swept(logical));
    }
    rect
}

fn transition_damage_with_shadow(
    rects: Vec<tessera_primitives::Rect>,
    style: tessera_desktop::window::WindowShadowStyle,
) -> Vec<tessera_primitives::Rect> {
    let margin = style.reach();
    rects
        .into_iter()
        .map(|rect| inflate_damage_rect(rect, margin))
        .collect()
}

impl CompositorRuntime<'_> {
    /// Damage from client surface commits since the previous assessment.
    /// Every presentation-visible surface class the scene draw pulls feeds
    /// the tracker: toplevels, subsurfaces, overlays (including the client
    /// cursor surface), lock surfaces, and the shell panel, in both SHM and
    /// dma-buf form.
    ///
    /// Also returns the resource ids of every surface sampled this pass. These
    /// are exactly the surfaces whose damage baseline the frame consumes, so
    /// they — and only they — may be marked presented after a successful
    /// submission (`[INV-ARCH-70]`).
    fn client_damage(
        &mut self,
        include_client_cursor: bool,
        offloaded_surface_ids: &[usize],
    ) -> (SplitClientDamage, Vec<usize>, super::scanout::PlaneSurfaces) {
        let server = &self.server;
        // Share one visibility/occlusion snapshot across the SHM and dma-buf
        // client lists (see `Server::desktop_frame_sets`): the damage pass
        // previously recomputed the O(windows × surfaces) occlusion walk once
        // per list, and the render/scanout paths repeat the same work again.
        let client_sets = server.desktop_frame_sets();
        let overlay = server.overlay_frames_with_cursor(include_client_cursor);
        let lock = server.lock_frames();
        let overlay_dmabuf = server.overlay_dmabuf_frames_with_cursor(include_client_cursor);
        let lock_dmabuf = server.lock_dmabuf_frames();
        let panel = server.shell_panel_frames();
        let panel_dmabuf = server.shell_panel_dmabuf_frames();
        let mut sampled = Vec::with_capacity(
            client_sets.shm.len() + overlay.len() + lock.len() + client_sets.dmabuf.len(),
        );
        // Only the ordinary desktop pass has this stacking. Preview layers
        // and transitions can sample pixels outside a surface's placement.
        use tessera_composite::presentation::DesktopOcclusion;
        let mut top_surface = None;
        let stack = if client_sets.shm.len() + client_sets.dmabuf.len() >= 2
            && !server.session_locked()
            && !server.show_desktop_in_effect()
            && !server.transitions_pending()
            && self.shell.vista_reveal().is_none()
            && !self.shell.reel_active()
        {
            let order =
                server.client_surface_frame_order_with(&client_sets.visible, &client_sets.occluded);
            top_surface = order.last().copied();
            if offloaded_surface_ids.is_empty() {
                DesktopOcclusion::from_stack(&order, &client_sets.shm, &client_sets.dmabuf)
            } else {
                DesktopOcclusion::default()
            }
        } else {
            DesktopOcclusion::default()
        };
        let damage = self.damage.client_damage.assess_scene(
            client_sets
                .shm
                .iter()
                .map(as_damage_frame)
                .chain(overlay.iter().map(as_damage_frame))
                .chain(lock.iter().map(as_damage_frame))
                .chain(client_sets.dmabuf.iter().map(as_damage_frame))
                .chain(overlay_dmabuf.iter().map(as_damage_frame))
                .chain(lock_dmabuf.iter().map(as_damage_frame))
                .chain(panel.iter().map(as_damage_frame))
                .chain(panel_dmabuf.iter().map(as_damage_frame))
                .inspect(|frame| sampled.push(frame.id())),
            offloaded_surface_ids,
            &stack,
        );
        let mut planes = super::scanout::PlaneSurfaces::from(client_sets);
        planes.top_surface = top_surface;
        (damage, sampled, planes)
    }

    /// Assess this frame's output damage from every change signal the
    /// compositor already tracks. Anything not provably unchanged resolves
    /// to [`FrameDamage::Full`]. [`FrameDamage::None`] is the only verdict
    /// that lets the caller skip rendering entirely, so the burden of proof
    /// is on "nothing changed".
    pub(super) fn assess_frame_damage(
        &mut self,
        assessment: DamageAssessment,
        include_client_cursor_overlay: bool,
    ) -> (AssessedFrameDamage, super::scanout::PlaneSurfaces) {
        let DamageAssessment {
            had_input,
            input_pointer_only,
            session_locked,
            cursor_hidden,
            cursor_shape,
            software_cursor,
            cursor_position,
            cursor_extent,
            scale,
            physical_size,
        } = assessment;
        // Modal chrome states whose transitions are not otherwise signed:
        // vista, Reel, keyboard-grabbing chrome (launcher),
        // Aperture, and modal/exclusive overlays.
        let chrome_mode = (
            self.shell.vista_active(),
            self.shell.reel_active(),
            self.shell.captures_keyboard(),
            self.shell.aperture_active(),
            self.shell.modal_or_exclusive_active(),
        );
        let ws_sig = self.server.workspace_signature();
        let outputs_revision = self.server.outputs_revision();
        let interaction_domain_revision = self.server.interaction_domain_revision();
        // Every "provably changed everything" signal is named and observed
        // individually. A single anonymous boolean left the loop with no way to
        // tell a forced full repaint from an over-conservative trigger, and the
        // latter is a standing performance defect: a 5 MP output repainting at
        // the panel rate because one term never turns off.
        let first_frame = self.frame_count == 0;
        let forced = self.damage.force_full_redraw;
        let freeze_capture = self.capture.aperture_freeze.needs_capture();
        let lock_changed = session_locked != self.damage.last_session_locked;
        let software_cursor_changed = software_cursor
            && self.damage.last_presented_cursor != Some((cursor_shape, cursor_hidden));
        // A software cursor shape or visibility change only alters pixels
        // inside the cursor sprite's swept footprint (old + new position and
        // max sprite extent). Treating it as `base_full` made hovering links
        // and text inside browsers on mirrored/software-cursor outputs repaint
        // the entire 3K/4K desktop dozens of times per second (ADR-0250).
        let effective_cursor_extent = self
            .damage
            .last_presented_cursor_pixels
            .map_or(cursor_extent, |(w, h)| {
                (w.max(h) as f32 / scale.max(0.001)).max(cursor_extent)
            });
        let software_cursor_change_rect = software_cursor_changed.then(|| {
            software_cursor_swept_rect(
                cursor_position,
                self.damage.last_presented_cursor_position,
                effective_cursor_extent,
                scale,
                self.input_acc.display_size,
            )
        });
        // A workspace slide translates entire page layers across the output, so
        // no localized rect describes it: every sampled frame is a full-output
        // repaint by construction. Per-window transitions are different — each
        // record reports the union of the rect it occupied and the rect it now
        // occupies through `transition_damage_rects`, inflated by the shadow
        // reach below. Treating every animation as full made each window move
        // or open repaint a 5 MP output at the panel rate and cut a 120 Hz
        // session to 60 Hz.
        let workspace_slide = self.server.workspace_slide_pending();
        // Per-window transitions are localized; only the workspace slide above
        // remains a full-output cause. The transition scan is intentionally
        // evaluated only when trace logging is enabled: it is a diagnostic, not
        // a per-frame decision input.
        // A live 3D model changes on its own animation clock and paints outside
        // the canvas damage vocabulary (the model pass owns every pixel it
        // covers). Media wallpaper contributes damage only when its absolute
        // source deadline elapsed or a decoded video frame is already waiting;
        // the mere existence of an animated source must not turn every
        // unrelated client event into a full-output composite. A fullscreen
        // window covers the output completely, so the wallpaper cannot be
        // visible: advancing it would repaint pixels that never reach the
        // display. The source still advances its wall clock, so unfullscreening
        // resumes in step.
        let wallpaper_full = !session_locked
            && !self.space_use.client_owns_output()
            && self.wallpaper.as_ref().is_some_and(|w| {
                w.has_active_model()
                    || w.next_frame_in()
                        .is_some_and(|remaining| remaining.is_zero())
            });
        // Server-side topology: workspace, output, and Interaction Domain model
        // changes feed both the scene and the chrome in full.
        let workspace_changed = self.last_ws_sig != Some(ws_sig);
        let outputs_changed = self.last_outputs_revision != Some(outputs_revision);
        if outputs_changed {
            // Absolute input follows each output's applied transform
            // (ADR-0273); backend outputs are rebuilt as Normal.
            let transforms = self
                .server
                .output_infos()
                .iter()
                .map(|output| (output.connector.clone(), output.geometry.transform))
                .collect();
            self.host.set_output_transforms(&transforms);
            // Each output's own color pipeline reaches its color-management
            // description (ADR-0274).
            let pipelines = self
                .server
                .output_infos()
                .iter()
                .filter(|output| output.kind.is_physical())
                .map(|output| {
                    let pipeline = self.host.output_color_pipeline(&output.connector);
                    (output.connector.clone(), pipeline)
                })
                .collect();
            self.server.set_output_color_pipelines(pipelines);
            self.server
                .set_output_dmabuf_scanout(self.host.output_dmabuf_scanout());
            // A mode, scale, or topology change can change the kernel's
            // answer for any plane key (ADR-0270).
            self.bypass.proof_cache.bump_epoch();
            // Rebuilt outputs start from "No Data" and VRR off; resend all.
            self.output_content_types.clear();
            self.output_vrr.clear();
            self.live.set_output_vrr(std::collections::BTreeMap::new());
            // Re-upload cursor sprites and per-output placements on the next
            // frame in case any output's transform, origin, or scale changed.
            self.damage.reset_cursor_baseline();
            // Re-negotiate video wallpaper decode resolution off the frame
            // thread when output geometry changes.
            if self
                .wallpaper
                .as_ref()
                .is_some_and(wallpaper::Wallpaper::is_video)
            {
                self.wallpaper_reload_pending = true;
            }
        }
        // Window changes move fullscreen ownership and the scanout candidate's
        // output assignment; a display config reload (`output_policy_dirty`)
        // can change `[[output]] vrr` without forcing a full-output repaint.
        //
        // `metadata` is included because a content-type change (`wp_content_type`)
        // re-derives each output's presentation policy — a video window becoming
        // fullscreen-owned switches the output to a video content type, and that
        // is a metadata fact with no geometry behind it.
        if outputs_changed
            || self.damage.take_output_policy_dirty()
            || self.windows.scope.scene_topology()
            || self.windows.scope.metadata
        {
            let windows = std::mem::take(&mut self.windows);
            self.update_output_presentation_policy(&windows.windows);
            self.windows = windows;
            self.server.refresh_surface_dmabuf_feedback();
        }
        let interaction_domains_changed = self.interaction_domains.last_interaction_domain_revision
            != Some(interaction_domain_revision);
        let chrome_mode_changed = self.damage.last_chrome_mode != Some(chrome_mode);
        // Compositor-owned chrome or window-decoration/layout mutations applied
        // outside the signed revision paths.
        let chrome_dirty = self.damage.chrome_dirty();
        let map_bounds = self
            .damage
            .isolated_window_change
            .take()
            .filter(|_| !session_locked && self.damage.human_only_domains)
            .and_then(|(bounds, mut old)| {
                old.extend(self.shell.painted_regions(self.input_acc.display_size)?);
                Some((bounds, old))
            });
        let map_is_scoped = map_bounds.is_some();
        let replacement = map_bounds
            .as_ref()
            .is_some_and(|(bounds, _)| bounds.len() == 2);
        let model_requires_full =
            (workspace_changed || interaction_domains_changed) && !map_is_scoped;
        let base_full = first_frame
            || forced
            || freeze_capture
            || lock_changed
            || wallpaper_full
            || workspace_slide
            || model_requires_full
            || outputs_changed
            || chrome_mode_changed
            || chrome_dirty;
        log::trace!(
            "damage: base_full={base_full} first={first_frame} forced={forced} \
             freeze={freeze_capture} lock={lock_changed} \
             cursor={software_cursor_changed} wallpaper={wallpaper_full} \
             workspace={workspace_changed} outputs={outputs_changed} \
             domains={interaction_domains_changed} chrome_mode={chrome_mode_changed} \
             chrome_dirty={chrome_dirty} workspace_slide={workspace_slide} \
             live_transition={}",
            self.server.live_transitions_pending()
        );

        let shadow_style = self
            .config
            .as_ref()
            .map(|config| config.ui.window_shadow)
            .unwrap_or_default();
        let transition_rects =
            transition_damage_with_shadow(self.server.transition_damage_rects(), shadow_style);

        // Localized extra damage rects for chrome and server state changes:
        let mut chrome_extra_rects = Vec::new();
        if let Some((bounds, chrome)) = map_bounds {
            chrome_extra_rects.extend(chrome);
            chrome_extra_rects.extend(
                bounds
                    .into_iter()
                    .map(|rect| decorated_window_bounds(rect, shadow_style)),
            );
        }

        // 1. The Dock's window strip is drawn by the shell client (ADR-0297);
        // its changes arrive as panel surface damage.

        // 2. When DND status changes: the indicator is drawn inside the
        // Control Center's controls card, whose own footprint covers it while
        // it is open, so nothing outside it depends on the flag. The minute
        // rollover used to repaint the status strip; that strip is gone
        // (ADR-0213) and the clock now lives on the desktop layer, whose own
        // damage report covers it, so neither change schedules a chrome
        // repaint here.

        // 3. Notification toasts are drawn by the shell client (ADR-0297);
        // their pixels arrive as panel surface damage.

        // 4. When window focus changes without client buffer commits. Focus is
        // metadata, so the frame's own window scope already says whether it
        // moved; no second walk of the surface table is needed.
        if self.windows.scope.metadata {
            let (rects, focused_id) =
                focus_change_damage_rects(&self.windows.windows, self.damage.last_focused_window);
            chrome_extra_rects.extend(rects);
            self.damage.last_focused_window = focused_id;
        }

        // Chrome damage: in-flight animations, plus the one-shot structural
        // changes a component reported while building the scene (a dock tile's
        // context menu opening or closing). Both repaint only what the shell can
        // localize; `None` (a component without a footprint) keeps the
        // conservative full-output repaint. The regions are damage in their own
        // right — a ticking dock spring advances every frame with no input and no
        // client commit — so they join the output rects below, not just the
        // pointer-path union.
        //
        // A caret blink *flip* is a third trigger and is not an animation
        // (Optics ADR-0151): it is a two-state phase, so exactly the frames on
        // which it landed owe a paint, and every other frame of a focused text
        // field owes nothing. `Shell::caret_flip_pending` is optics-ui's own
        // transition query and is what carries it — folding a caret into
        // `anim_pending` instead would make every focused field render at the
        // panel rate, the defect that held a compositor at ~50% GPU on an idle
        // window.
        let scene_changed = self.shell.take_scene_changed();
        let chrome_repaint = scene_changed
            || self.shell.anim_pending()
            || self.shell.damage_pending()
            || self.shell.caret_flip_pending();
        let chrome_anim_region = if chrome_repaint {
            self.shell
                .chrome_damage_regions(self.input_acc.display_size, scene_changed)
        } else {
            None
        };
        let base_full =
            base_full || (chrome_repaint && chrome_anim_region.is_none() && !map_is_scoped);

        // Pointer-only input repaints the cursor sprite's swept area plus
        // the chrome region that reacts to the pointer (hover highlights,
        // the software cursor, magnify tooltips).
        //
        // Non-pointer input (keys, buttons, scroll, touch) never writes
        // desktop pixels itself. Its visual consequences are all carried by
        // signals that already exist on this exact frame: a client buffer
        // commit is `ClientDamage`; a focus/stacking/state change moves the
        // window signature into `base_full`; a chrome control activation
        // moves `chrome_dirty`/`chrome_mode`; an animation moves
        // `chrome_anim_region`. Collapsing every one of those into `Full`
        // here (the old behaviour) made a scroll inside one window — whose
        // actual footprint is a handful of damage rects on that window —
        // repaint the entire output at 120 Hz on high-resolution panels.
        // The input event itself therefore contributes no output damage.
        let input_damage: Option<Vec<tessera_primitives::Rect>> = if had_input && !base_full {
            if input_pointer_only {
                let display = self.input_acc.display_size;
                // The union of the previous and current cursor footprints —
                // a moving sprite leaves stale pixels at its old position
                // that must repaint even though nothing draws there anymore.
                // Only a software cursor paints into the primary framebuffer;
                // a hardware cursor plane commits out-of-band without dirtying
                // composite output pixels.
                let cursor_rect = software_cursor.then(|| {
                    software_cursor_swept_rect(
                        cursor_position,
                        self.damage.last_presented_cursor_position,
                        effective_cursor_extent,
                        scale,
                        display,
                    )
                });
                // Chrome hover state can change anywhere along the pointer's
                // path; union the animated-chrome footprint when one is
                // known, and the pointer-capture band when it is not (the
                // shell reports no footprint only when it cannot localize,
                // which then falls back to full below).
                match (chrome_anim_region.as_ref(), cursor_rect) {
                    // Chrome animation footprints stay disjoint from each
                    // other and from the pointer sweep: a region that does not
                    // intersect the pointer simply travels alongside it, and
                    // the compositor's KMS hint takes the list as-is.
                    (Some(regions), Some(rect)) => {
                        let mut regions = regions.clone();
                        match regions
                            .iter_mut()
                            .find(|region| region.intersect(rect).is_some())
                        {
                            Some(region) => *region = region.union(rect),
                            None => regions.push(rect),
                        }
                        Some(regions)
                    }
                    (Some(regions), None) => Some(regions.clone()),
                    (None, cursor_rect) => {
                        // Chrome under the pointer reacts somewhere; ask it
                        // where. A component that cannot bound that reaction
                        // still answers `None`, which keeps the conservative
                        // full-output verdict.
                        match self.shell.pointer_damage_regions(
                            cursor_position.0,
                            cursor_position.1,
                            display,
                        ) {
                            Some(regions) => {
                                let mut regions = regions;
                                if let Some(rect) = cursor_rect {
                                    regions.push(rect);
                                }
                                Some(regions)
                            }
                            None => None,
                        }
                    }
                }
            } else if !self.shell.captures_keyboard() {
                // See the comment above: non-pointer input aimed at the
                // desktop/client scene has no compositor pixel footprint of
                // its own and its client-visible consequences arrive as a
                // buffer commit (`ClientDamage`) or a structural signal in
                // `base_full`. A scroll inside one window must not repaint
                // the whole output at the panel refresh rate.
                Some(Vec::new())
            } else {
                // Keyboard is captured by compositor chrome (launcher,
                // Control Center, Pivot). The chrome drew into
                // compositor-owned pixels and its own change report is the
                // only reliable signal, but a captured key has unbounded
                // chrome reach (cursor keys, typed text that reshapes the
                // panel) — keep the conservative full repaint.
                None
            }
        } else {
            None
        };
        let output_full = base_full || input_damage.is_none() && had_input;

        self.last_ws_sig = Some(ws_sig);
        self.last_outputs_revision = Some(outputs_revision);
        self.interaction_domains.last_interaction_domain_revision =
            Some(interaction_domain_revision);
        self.damage.last_session_locked = session_locked;
        self.damage.last_chrome_mode = Some(chrome_mode);
        self.damage.clear_chrome_dirty();

        // Always collect client damage so surface baseline generations advance
        // in lockstep with client commits across all frames.
        let active_overlay_surfaces = self.bypass.plane_state.active_surface_ids();
        let (client_split, sampled_surface_ids, planes) =
            self.client_damage(include_client_cursor_overlay, &active_overlay_surfaces);
        let overlay_buffer_changed = client_split.overlay_buffer_changed;
        let changed_overlay_surfaces = client_split.changed_overlay_surfaces;
        let (output, primary_output) = if output_full {
            (FrameDamage::Full, FrameDamage::Full)
        } else {
            // Pointer-only input, localized chrome animations, and chrome dirty
            // footprints join the client damage as additional physical rectangles.
            let mut extra: Vec<tessera_primitives::Rect> = Vec::new();
            if let Some(regions) = chrome_anim_region {
                // Already disjoint per component; do not union here.
                extra.extend(regions);
            }
            if let Some(rects) = input_damage {
                extra.extend(rects);
            }
            if let Some(rect) = software_cursor_change_rect {
                extra.push(rect);
            }
            if !transition_rects.is_empty() {
                extra.extend(transition_rects);
            }
            extra.extend(chrome_extra_rects);
            let total_base = client_split.total.into_frame_damage(scale, physical_size);
            let primary_base = client_split
                .primary_only
                .into_frame_damage(scale, physical_size);
            if extra.is_empty() {
                (total_base, primary_base)
            } else {
                let extra_frame = logical_rects_to_frame(extra, scale, physical_size);
                let combine = |base: FrameDamage, extra: FrameDamage| match base {
                    FrameDamage::Full => FrameDamage::Full,
                    other => union_frame_damage(extra, other),
                };
                let total = combine(total_base, extra_frame.clone());
                let primary = combine(primary_base, extra_frame);
                (total, primary)
            }
        };
        // A frame that never reached gfx's submit point (acquire timeout,
        // surface loss before recording) has no epoch entry. Carry its damage
        // forward instead of collapsing to Full: the next successful submit is
        // the transaction that commits it.
        if log::log_enabled!(target: "tessera::cpu_frame", log::Level::Trace) {
            log::trace!(target: "tessera::cpu_frame",
                "assessment={} assessed={} primary={} pending={} replacement={replacement} first={first_frame} forced={forced} freeze={freeze_capture} lock={lock_changed} wallpaper={wallpaper_full} workspace={workspace_changed} slide={workspace_slide} outputs={outputs_changed} domains={interaction_domains_changed} model_full={model_requires_full} chrome_mode={chrome_mode_changed} chrome_dirty={chrome_dirty} unbounded_input={}",
                self.damage.client_damage.assessment_sequence(), gpu_timing::damage_kind(&output),
                gpu_timing::damage_kind(&primary_output), self.damage.pending_damage.as_ref().map_or("none", gpu_timing::damage_kind), !base_full && output_full);
        }
        let (output, primary_output) = match self.damage.pending_damage.take() {
            Some(pending) => (
                union_frame_damage(pending.clone(), output),
                union_frame_damage(pending, primary_output),
            ),
            None => (output, primary_output),
        };
        match &output {
            FrameDamage::Full => log::trace!("damage: output=Full"),
            FrameDamage::None => log::trace!("damage: output=None"),
            FrameDamage::Area(rects) => log::trace!(
                "damage: output=Area({} rects, area={})",
                rects.len(),
                rects
                    .iter()
                    .map(|r| (r.size.w.max(0) as i64) * (r.size.h.max(0) as i64))
                    .sum::<i64>()
            ),
        }
        (
            AssessedFrameDamage {
                output,
                primary_output,
                overlay_buffer_changed,
                changed_overlay_surfaces,
                sampled_surface_ids,
            },
            planes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_replacement_retains_both_footprints_and_rejects_unsafe_changes() {
        use std::slice::from_ref;
        let mut old = floating(1, 120, 60, true);
        let mut new = floating(2, 1500, 700, true);
        assert_eq!(
            isolated_window_bounds(from_ref(&old), from_ref(&new)),
            Some(vec![
                tessera_primitives::Rect::new(120, 60, 640, 480),
                tessera_primitives::Rect::new(1500, 700, 640, 480),
            ])
        );
        old.modal = true;
        assert_eq!(isolated_window_bounds(from_ref(&old), from_ref(&new)), None);
        old.modal = false;
        new.read_only = true;
        assert_eq!(isolated_window_bounds(from_ref(&old), from_ref(&new)), None);
        new.read_only = false;
        assert_eq!(isolated_window_bounds(&[old, new], &[]), None);
    }

    #[test]
    fn isolated_ordinary_map_and_unmap_cover_the_focused_window_and_shadow() {
        use std::slice::from_ref;
        let mut w = floating(1, 120, 60, true);
        let rect = tessera_primitives::Rect::new(120, 60, 640, 480);
        assert_eq!(isolated_window_bounds(&[], from_ref(&w)), Some(vec![rect]));
        assert_eq!(isolated_window_bounds(from_ref(&w), &[]), Some(vec![rect]));
        assert_eq!(isolated_window_bounds(from_ref(&w), from_ref(&w)), None);
        let shadow =
            decorated_window_bounds(rect, tessera_desktop::window::WindowShadowStyle::Soft);
        assert_eq!(shadow.intersect(rect), Some(rect));
        assert!(shadow.size.w > rect.size.w && shadow.size.h > rect.size.h);
        w.modal = true;
        assert_eq!(isolated_window_bounds(&[], from_ref(&w)), None);
        w.modal = false;
        w.read_only = true;
        assert_eq!(isolated_window_bounds(from_ref(&w), &[]), None);
    }

    #[test]
    fn test_inv_arch_160_software_cursor_shape_change_stays_localized() {
        let rect = software_cursor_swept_rect(
            (500.0, 300.0),
            Some((900, 500)), // logical (450, 250) at scale 2.0
            32.0,
            2.0,
            (1920.0, 1080.0),
        );
        assert_eq!(rect, tessera_primitives::Rect::new(418, 218, 114, 114));
        assert!(rect.size.w < 1920 && rect.size.h < 1080);
        // Clamped to display edges without leaking full-output bounds.
        let edge = software_cursor_swept_rect((4.0, 4.0), None, 32.0, 1.0, (1920.0, 1080.0));
        assert_eq!(edge, tessera_primitives::Rect::new(0, 0, 36, 36));
    }

    fn floating(id: u64, x: i32, y: i32, activated: bool) -> tessera_desktop::window::Window {
        let mut window = tessera_desktop::window::Window {
            id: tessera_desktop::window::WindowId(id),
            position: tessera_primitives::Point { x, y },
            size: tessera_primitives::Size { w: 640, h: 480 },
            layout_role: tessera_desktop::layout::LayoutRole::Floating,
            ..Default::default()
        };
        window.state.activated = activated;
        window
    }

    #[test]
    fn focus_change_margin_covers_every_shadow_style() {
        use tessera_desktop::window::WindowShadowStyle;
        for style in [
            WindowShadowStyle::None,
            WindowShadowStyle::Resize,
            WindowShadowStyle::Soft,
        ] {
            assert!(
                style.reach() <= FOCUS_CHANGE_DAMAGE_MARGIN,
                "{style:?} shadow reaches beyond the focus-change repaint"
            );
        }
    }

    #[test]
    fn test_inv_arch_162_overlay_window_activation_toggle_dirties_primary_shadow() {
        use tessera_desktop::window::WindowId;
        // Window 7 is the offloaded overlay window. Its buffer never commits
        // while focus toggles, so only this path can repaint its shadow.
        let active = [floating(7, 100, 100, true), floating(8, 900, 100, false)];
        let (rects, focused) = focus_change_damage_rects(&active, Some(WindowId(8)));
        assert_eq!(focused, Some(WindowId(7)));
        let expected = |x| {
            tessera_primitives::Rect::new(
                x - FOCUS_CHANGE_DAMAGE_MARGIN,
                100 - FOCUS_CHANGE_DAMAGE_MARGIN,
                640 + FOCUS_CHANGE_DAMAGE_MARGIN * 2,
                480 + FOCUS_CHANGE_DAMAGE_MARGIN * 2,
            )
        };
        assert_eq!(rects, vec![expected(100), expected(900)]);

        // Deactivating it (focus to chrome: nothing activated) still repaints it.
        let inactive = [floating(7, 100, 100, false), floating(8, 900, 100, false)];
        let (rects, focused) = focus_change_damage_rects(&inactive, Some(WindowId(7)));
        assert_eq!(focused, None);
        assert_eq!(rects, vec![expected(100)]);

        // Unchanged focus adds no Primary damage, so steady-state buffer
        // swaps can stay on the overlay-only path.
        let (rects, focused) = focus_change_damage_rects(&active, Some(WindowId(7)));
        assert!(rects.is_empty());
        assert_eq!(focused, Some(WindowId(7)));
    }
}
