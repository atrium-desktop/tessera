use super::*;

// Backdrop effect-cache region algebra and the slot-fingerprint policy live
// in `tessera-composite` (api tier); the composition root keeps the
// chrome-typed mappings, the DAG planner (core types), and every GPU-owned
// executor.
/// Convert output damage to the physical-pixel damage scope a Canvas pass
/// accepts. Re-exported from the api value layer.
pub(super) use tessera_composite::presentation::frame_damage_scope;

/// Begin an overlay pass over the currently presented content.
///
/// Production compositing merges the desktop scene and shell chrome into a
/// single Canvas pass; this helper is retained for pass-boundary unit tests.
#[cfg(test)]
pub(super) fn begin_overlay_frame<'c, 'surface>(
    canvas: &'c mut optics_gfx::Canvas,
    frame: &'c mut optics_gfx::Frame<'surface>,
    damage: Vec<optics_gfx::CanvasRenderArea>,
) -> Result<optics_gfx::CanvasSession<'c, &'c mut optics_gfx::Frame<'surface>>, optics_gfx::Error> {
    canvas.begin_session(
        frame,
        optics_gfx::CanvasPassOptions {
            clear: None,
            damage,
        },
    )
}

/// Begin a compositor canvas pass with the opaque clear invariant owned by
/// `tessera-composite`.
pub(super) use tessera_composite::presentation::begin_opaque_frame;

/// Begin an opaque output pass clipped to the accumulated damage for this
/// ring slot. The full scene may still be submitted, but rasterization,
/// texture sampling, blending and framebuffer writes stay inside the scissor.
#[cfg(test)]
pub(super) fn begin_opaque_frame_repaint<'c, 'surface>(
    canvas: &'c mut optics_gfx::Canvas,
    frame: &'c mut optics_gfx::Frame<'surface>,
    size: (u32, u32),
    clear: u32,
    repaint: &FrameDamage,
) -> Result<optics_gfx::CanvasSession<'c, &'c mut optics_gfx::Frame<'surface>>, optics_gfx::Error> {
    debug_assert_eq!(clear >> 24, 0xff, "compositor pass clear must be opaque");
    let damage = frame_damage_scope(repaint, size);
    canvas.begin_session(
        frame,
        optics_gfx::CanvasPassOptions {
            clear: Some(clear),
            damage,
        },
    )
}

/// One slot's frozen trigger-frame snapshot.
struct ScreenshotCapture {
    image: optics_gfx::Image,
    size: (u32, u32),
    format: optics_gfx::Format,
}

/// Frozen desktop snapshot shown while the screenshot selector is open.
///
/// On the trigger frame the whole frame — desktop scene *and* chrome — is
/// rendered into a full-resolution offscreen image; every later frame
/// samples that image and renders only the selector on top, so the screen
/// keeps showing exactly the trigger frame until the user confirms or
/// cancels. Images are indexed by frame slot for the same in-flight reason
/// as [`BackdropGraphExecutor`]: a slot is rewritten only after `begin_frame`
/// has waited its fence.
///
/// Session flow: `ScreenshotFreeze::request_open` arms a session and
/// defers the selector opening; the capture frame renders the normal frame
/// into the target (the selector is not open yet, so its scrim stays out
/// of the snapshot), then the compositor opens the selector over the
/// frozen image. `ScreenshotFreeze::should_disarm` ends the session
/// once the selector closes.
/// Cursor state sampled at a capture trigger instant — a pure value owned
/// by `tessera-composite` (shared by one-shot captures and streams).
pub(super) use tessera_composite::presentation::CaptureCursorState;

pub(super) struct ScreenshotFreeze {
    captures: Vec<Option<ScreenshotCapture>>,
    active_slot: Option<usize>,
    /// Logical cursor state sampled synchronously with the trigger, before a
    /// later input batch or capture frame can move it.
    trigger_cursor: Option<CaptureCursorState>,
    /// A freeze session is in progress (requested, capturing, or frozen).
    pub(super) armed: bool,
    /// The snapshot holds the trigger frame.
    pub(super) captured: bool,
    /// Capture failed; the session degrades to the live scene.
    pub(super) failed: bool,
    /// The selector opens once the capture frame has been rendered.
    pub(super) pending_open: bool,
    /// The selector was opened under this session.
    pub(super) opened: bool,
}

impl ScreenshotFreeze {
    pub(super) fn new() -> Self {
        Self {
            captures: Vec::new(),
            active_slot: None,
            trigger_cursor: None,
            armed: false,
            captured: false,
            failed: false,
            pending_open: false,
            opened: false,
        }
    }

    /// Arm a freeze session; the selector opens after the capture frame.
    pub(super) fn request_open(&mut self, cursor: Option<CaptureCursorState>) {
        if self.armed {
            return;
        }
        self.armed = true;
        self.captured = false;
        self.failed = false;
        self.pending_open = true;
        self.opened = false;
        self.active_slot = None;
        self.trigger_cursor = cursor;
    }

    /// Whether this frame must render the scene into the snapshot target.
    pub(super) fn needs_capture(&self) -> bool {
        self.armed && !self.captured && !self.failed
    }

    /// Whether the frozen snapshot replaces the live scene this frame.
    pub(super) fn active(&self) -> bool {
        self.armed && self.captured && !self.failed
    }

    pub(super) fn mark_captured(&mut self, slot: usize) {
        self.active_slot = Some(slot);
        self.captured = true;
    }

    pub(super) fn trigger_cursor(&self) -> Option<CaptureCursorState> {
        self.trigger_cursor
    }

    pub(super) fn mark_opened(&mut self) {
        self.pending_open = false;
        self.opened = true;
    }

    /// The selector closed (confirmed or cancelled); the frame that closed
    /// it still presents the snapshot, so live rendering resumes next frame.
    pub(super) fn should_disarm(&self, selector_active: bool) -> bool {
        self.armed && self.opened && !selector_active
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
        self.captured = false;
        self.failed = false;
        self.pending_open = false;
        self.opened = false;
        self.active_slot = None;
        self.trigger_cursor = None;
    }

    /// Drop cached snapshot targets after a surface resize or rebuild where
    /// the stored dimensions no longer match the presentation surface.
    pub(super) fn release_targets(&mut self) {
        self.disarm();
        self.captures.clear();
    }

    /// The snapshot image, once the trigger frame has been captured.
    pub(super) fn image(&self) -> Option<&optics_gfx::Image> {
        if !self.captured {
            return None;
        }
        self.captures
            .get(self.active_slot?)?
            .as_ref()
            .map(|capture| &capture.image)
    }

    pub(super) fn target_mut(&mut self, slot: usize) -> Option<&mut optics_gfx::Image> {
        self.captures
            .get_mut(slot)?
            .as_mut()
            .map(|capture| &mut capture.image)
    }

    /// Allocate (or reuse) this frame slot's full-resolution snapshot target.
    pub(super) fn ensure_target(
        &mut self,
        device: &optics_gfx::Device,
        surface: &optics_gfx::Surface,
        slot: usize,
        surface_size: (u32, u32),
    ) -> bool {
        let format = match surface.format() {
            optics_gfx::Format::Rgba8Unorm | optics_gfx::Format::Bgra8Unorm => {
                optics_gfx::Format::Rgba8Unorm
            }
            other => {
                log::warn!(
                    "screenshot: frame freeze unavailable for surface format {other:?}; falling back to live scene"
                );
                return false;
            }
        };
        if surface_size.0 == 0 || surface_size.1 == 0 {
            return false;
        }

        if self.captures.len() <= slot {
            self.captures.resize_with(slot + 1, || None);
        }
        let stale = self.captures[slot]
            .as_ref()
            .is_none_or(|capture| capture.size != surface_size || capture.format != format);
        if stale {
            match optics_gfx::Image::render_target(device, surface_size.0, surface_size.1, format) {
                Ok(image) => {
                    self.captures[slot] = Some(ScreenshotCapture {
                        image,
                        size: surface_size,
                        format,
                    });
                }
                Err(error) => {
                    log::warn!(
                        "screenshot: failed to allocate freeze target ({error}); falling back to live scene"
                    );
                    return false;
                }
            }
        }
        true
    }
}

pub(super) fn draw_wallpaper_background(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    wallpaper: &mut Option<wallpaper::Wallpaper>,
    logical_size: (u32, u32),
    scale: f32,
) {
    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    if let Some(wallpaper) = wallpaper.as_mut() {
        wallpaper.draw_cover(device, canvas, logical_size.0 as f32, logical_size.1 as f32);
    }
    canvas.restore();
}

/// Pre-collected desktop frame lists and surface z-order for one composited
/// frame, shared across backdrop capture and multi-output passes so the
/// O(windows × surfaces) visibility/occlusion walk runs once per frame.
pub(super) struct PreparedDesktopFrames<'a> {
    pub(super) shm: Vec<tessera_primitives::SurfacePixels<'a>>,
    pub(super) dmabuf: Vec<tessera_primitives::SurfaceDmabuf>,
    pub(super) order: Vec<usize>,
}

impl<'a> PreparedDesktopFrames<'a> {
    pub(super) fn collect(server: &'a tessera_wayland::Server) -> Self {
        let sets = server.desktop_frame_sets();
        let order = server.client_surface_frame_order_with(&sets.visible, &sets.occluded);
        Self {
            shm: sets.shm,
            dmabuf: sets.dmabuf,
            order,
        }
    }
}

/// Draw the client scene from the frame's own window observation.
///
/// `windows` is passed in rather than re-derived: the composition root already
/// observed the window set once this frame, and every redraw path (union,
/// per-output target, freeze capture) must see the same snapshot the damage pass
/// assessed. Re-deriving here would re-walk the surface table once per output.
pub(super) fn draw_client_scene(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    windows: &[tessera_desktop::window::Window],
    scale: f32,
    retain_preview_sources: bool,
    shadow_style: tessera_desktop::window::WindowShadowStyle,
    offloaded_layer: Option<OffloadedSceneLayer>,
    precomputed: Option<&PreparedDesktopFrames<'_>>,
) {
    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    let owned_frames;
    let (shm, dmabuf, surface_order): (
        &[tessera_primitives::SurfacePixels<'_>],
        &[tessera_primitives::SurfaceDmabuf],
        &[usize],
    ) = if retain_preview_sources {
        owned_frames = PreparedDesktopFrames {
            shm: server.client_preview_surface_frames(),
            dmabuf: server.client_preview_surface_dmabuf_frames(),
            order: server.client_preview_surface_frame_order(),
        };
        (&owned_frames.shm, &owned_frames.dmabuf, &owned_frames.order)
    } else if let Some(prepared) = precomputed {
        (&prepared.shm, &prepared.dmabuf, &prepared.order)
    } else {
        owned_frames = PreparedDesktopFrames::collect(server);
        (&owned_frames.shm, &owned_frames.dmabuf, &owned_frames.order)
    };
    renderer.gc(server.live_surface_ids());
    if let Some(slide) = server.workspace_slide_presentation() {
        let output = slide.output;
        let animated_windows = slide
            .layers
            .iter()
            .flat_map(|layer| layer.windows.iter().copied())
            .collect::<std::collections::HashSet<_>>();
        let static_windows = shm
            .iter()
            .filter_map(|frame| frame.window)
            .chain(dmabuf.iter().filter_map(|frame| frame.window))
            .filter(|window| !animated_windows.contains(window))
            .collect::<std::collections::HashSet<_>>();
        if !static_windows.is_empty() {
            renderer.draw_workspace_surface_layer(
                device,
                canvas,
                surface_order,
                shm,
                dmabuf,
                tessera_composite::WorkspaceSurfaceLayer::new(windows, &static_windows),
            );
        }
        for layer in slide.layers {
            let window_filter = layer
                .windows
                .into_iter()
                .collect::<std::collections::HashSet<_>>();
            canvas.save();
            // The page clip moves with the page, while the output framebuffer
            // supplies the final viewport clip. Adjacent pages therefore meet
            // at one exact edge and can never paint over one another.
            canvas.clip_rect(
                output.origin.x as f32 + layer.offset_x,
                output.origin.y as f32,
                output.size.w as f32,
                output.size.h as f32,
            );
            canvas.translate(layer.offset_x, 0.0);
            renderer.draw_workspace_surface_layer(
                device,
                canvas,
                surface_order,
                shm,
                dmabuf,
                tessera_composite::WorkspaceSurfaceLayer::new(windows, &window_filter),
            );
            canvas.restore();
        }
    } else if let Some(offloaded) = offloaded_layer {
        let (excluded, underlay_hole) = match offloaded {
            OffloadedSceneLayer::OverlayWindow(window) => {
                (std::collections::HashSet::from([window]), None)
            }
            OffloadedSceneLayer::UnderlayHole(surface_id) => {
                (std::collections::HashSet::new(), Some(surface_id))
            }
        };
        renderer.draw_surfaces_ordered_with_window_shadows_and_underlay(
            device,
            canvas,
            surface_order,
            shm,
            dmabuf,
            windows,
            shadow_style,
            &excluded,
            underlay_hole,
        );
    } else {
        renderer.draw_surfaces_ordered_with_window_shadows(
            device,
            canvas,
            surface_order,
            shm,
            dmabuf,
            windows,
            shadow_style,
        );
    }
    // ADR-0029 close transitions: fading ghosts of just-closed windows paint
    // above the live desktop (they always unmap topmost relative to their
    // own tree; ghosts cannot occlude anything that is still interactive
    // because nothing below them changes while they fade).
    let ghosts = server.closing_frame_views();
    if !ghosts.is_empty() {
        renderer.draw_closing_frames(device, canvas, &ghosts);
    }
    canvas.restore();
}

/// The supervised shell's panel (ADR-0297): above every client window and
/// below compositor-owned chrome and protocol overlays. The server withholds
/// it while the session is locked or compositor chrome owns the output.
pub(super) fn draw_shell_panel(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    scale: f32,
) {
    if !server.shell_panel_presented() {
        return;
    }
    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    renderer.draw_toplevels(device, canvas, &server.shell_panel_frames(), (0.0, 0.0));
    renderer.draw_dmabuf_toplevels(
        device,
        canvas,
        &server.shell_panel_dmabuf_frames(),
        (0.0, 0.0),
    );
    canvas.restore();
}

/// Render vector strokes, highlighters, arrows, and rectangles from the screen
/// annotation glass (`ChromeLayer::Annotation`, ADR-0316) natively onto the
/// Primary canvas with smooth GPU-antialiased paths.
pub(super) fn draw_annotation_strokes(
    canvas: &optics_gfx::CanvasCommands<'_>,
    strokes: &[tessera_shell::AnnotationStroke],
    scale: f32,
) {
    if strokes.is_empty() {
        return;
    }
    let Ok(arena) = optics_gfx::Arena::with_capacity(64 * 1024) else {
        return;
    };
    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    for stroke in strokes {
        if stroke.points.is_empty() {
            continue;
        }
        let color = optics_gfx::rgba(
            stroke.color[0],
            stroke.color[1],
            stroke.color[2],
            stroke.color[3],
        );
        let brush = optics_gfx::Brush::solid(color);
        let style = optics_gfx::StrokeStyle {
            width: stroke.width,
            cap: optics_gfx::LineCap::Round,
            join: optics_gfx::LineJoin::Round,
            ..Default::default()
        };
        match stroke.tool {
            tessera_shell::AnnotationTool::Pen | tessera_shell::AnnotationTool::Highlighter => {
                let Ok(path) = optics_gfx::Path::new(&arena) else {
                    continue;
                };
                let pts = &stroke.points;
                path.move_to(pts[0].0, pts[0].1);
                if pts.len() == 1 {
                    path.line_to(pts[0].0 + 0.1, pts[0].1 + 0.1);
                } else if pts.len() == 2 {
                    path.line_to(pts[1].0, pts[1].1);
                } else {
                    for i in 1..(pts.len() - 1) {
                        let mid_x = (pts[i].0 + pts[i + 1].0) * 0.5;
                        let mid_y = (pts[i].1 + pts[i + 1].1) * 0.5;
                        path.quad_to(pts[i].0, pts[i].1, mid_x, mid_y);
                    }
                    let last = pts[pts.len() - 1];
                    path.line_to(last.0, last.1);
                }
                canvas.stroke_path(&path, style, &brush);
            }
            tessera_shell::AnnotationTool::Arrow => {
                if stroke.points.len() < 2 {
                    continue;
                }
                let (x0, y0) = stroke.points[0];
                let (x1, y1) = stroke.points[1];
                let Ok(path) = optics_gfx::Path::new(&arena) else {
                    continue;
                };
                path.move_to(x0, y0);
                path.line_to(x1, y1);
                let dx = x1 - x0;
                let dy = y1 - y0;
                let len = (dx * dx + dy * dy).sqrt();
                if len > 4.0 {
                    let head = (len * 0.25).clamp(10.0, 22.0);
                    let ux = dx / len;
                    let uy = dy / len;
                    let px = -uy;
                    let py = ux;
                    let back_x = x1 - ux * head;
                    let back_y = y1 - uy * head;
                    let wing = head * 0.55;
                    path.move_to(back_x + px * wing, back_y + py * wing);
                    path.line_to(x1, y1);
                    path.line_to(back_x - px * wing, back_y - py * wing);
                }
                canvas.stroke_path(&path, style, &brush);
            }
            tessera_shell::AnnotationTool::Rect => {
                if stroke.points.len() < 2 {
                    continue;
                }
                let (x0, y0) = stroke.points[0];
                let (x1, y1) = stroke.points[1];
                let rx = x0.min(x1);
                let ry = y0.min(y1);
                let rw = (x1 - x0).abs();
                let rh = (y1 - y0).abs();
                if rw > 1.0 && rh > 1.0 {
                    canvas.stroke_rrect(rx, ry, rw, rh, 6.0, 6.0, color, stroke.width);
                }
            }
            tessera_shell::AnnotationTool::Text => {}
        }
    }
    canvas.restore();
}

/// Input-method popups, drag icons, and client cursor surfaces are protocol
/// overlays, not ordinary client content. Draw them after compositor chrome
/// so a Dock or status bar cannot cover the candidate panel or cursor.
/// Draw protocol overlays (IME popups, drag icons, the client cursor surface).
///
/// `windows` is the frame's own observation; it is threaded through rather than
/// re-derived so every pass in a frame describes the same desktop.
pub(super) fn draw_client_overlays(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    _windows: &[tessera_desktop::window::Window],
    scale: f32,
    include_cursor: bool,
    cursor_position: Option<(f32, f32)>,
) {
    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    let overlay_shm = server.overlay_frames_with_cursor_at(include_cursor, cursor_position);
    let overlay_dmabuf =
        server.overlay_dmabuf_frames_with_cursor_at(include_cursor, cursor_position);
    renderer.draw_toplevels(device, canvas, &overlay_shm, (0.0, 0.0));
    renderer.draw_dmabuf_toplevels(device, canvas, &overlay_dmabuf, (0.0, 0.0));
    canvas.restore();
}

/// Fail-closed session-lock composition. The opaque physical-pixel fill is
/// emitted after all normal desktop/chrome work, then only surfaces owned by
/// the active lock client (plus its cursor) are allowed above it.
pub(super) fn draw_lock_scene(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    _windows: &[tessera_desktop::window::Window],
    physical_size: (u32, u32),
    scale: f32,
) {
    canvas.save();
    canvas.fill_rect(
        0.0,
        0.0,
        physical_size.0 as f32,
        physical_size.1 as f32,
        optics_gfx::rgba(0, 0, 0, 255),
    );
    canvas.restore();

    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    let shm = server.lock_frames();
    let dmabuf = server.lock_dmabuf_frames();
    renderer.gc(server.live_surface_ids());
    renderer.draw_toplevels(device, canvas, &shm, (0.0, 0.0));
    renderer.draw_dmabuf_toplevels(device, canvas, &dmabuf, (0.0, 0.0));
    canvas.restore();
}

/// Vista scene (M9): the desktop dimmed, then every visible window drawn
/// as a live thumbnail on the shared `tessera_shell::layout::vista` grid — the exact
/// geometry the vista chrome uses for its frames, labels, and hit-testing.
/// Z-order is preserved bottom-to-top so overlapping thumbnails read like
/// the desktop stack. `progress` (0..1) is the chrome's reveal animation:
/// thumbnails interpolate from each window's real geometry into its grid
/// cell (and the scrim fades in) instead of popping onto the grid.
pub(super) fn draw_vista_scene(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    wallpaper: Option<&wallpaper::Wallpaper>,
    windows: &[tessera_desktop::window::Window],
    all_windows: &[tessera_desktop::window::Window],
    logical_size: (u32, u32),
    scale: f32,
    scheme: tessera_desktop::settings::ColorScheme,
    progress: f32,
    layout: Option<&tessera_shell::layout::vista::VistaLayout>,
) {
    // Coalesce every SHM upload across rail miniatures and main thumbnails into
    // one Vulkan upload batch (`vkQueueSubmit`) per frame.
    let _uploads = device.uploads_begin();

    let t = progress.clamp(0.0, 1.0);
    let design = tessera_design::Design::for_scheme(scheme);
    let scrim_alpha = (198.0 * t).round() as u8;
    let (scrim_r, scrim_g, scrim_b) = vista_scrim(scheme);
    canvas.save();
    canvas.fill_rect(
        0.0,
        0.0,
        logical_size.0 as f32 * scale,
        logical_size.1 as f32 * scale,
        optics_gfx::rgba(scrim_r, scrim_g, scrim_b, scrim_alpha),
    );
    canvas.restore();

    let snapshot = server.workspace_snapshot();
    let rail = snapshot.outputs.first().filter(|o| o.workspaces.len() > 1);
    // Both views sample the same surface trees in this frame. Keep their
    // selection rules separate, but walk Wayland and index the union once.
    let mut ids: std::collections::HashSet<_> = windows.iter().map(|w| w.id).collect();
    let mut membership = std::collections::HashMap::new();
    if let Some(output) = rail {
        for (i, workspace) in output.workspaces.iter().enumerate() {
            membership.extend(workspace.toplevels.iter().map(|&id| (id, i)));
        }
        ids.extend(
            all_windows
                .iter()
                .filter(|w| !w.minimized && membership.contains_key(&w.id))
                .map(|w| w.id),
        );
    }
    let shm = server.client_preview_frames_for(&ids);
    let dmabuf = server.client_preview_dmabuf_frames_for(&ids);
    let batch = tessera_composite::PreviewSurfaces::new(
        &server.client_preview_frame_order_for(&ids),
        &shm,
        &dmabuf,
    );
    let display = tessera_primitives::Rect::new(0, 0, logical_size.0 as i32, logical_size.1 as i32);

    if let Some(output) = rail {
        draw_workspace_rail_tiles(
            canvas,
            device,
            renderer,
            server,
            wallpaper,
            all_windows,
            output,
            &membership,
            &batch,
            display,
            &design,
            scale,
            t,
        );
    }

    if windows.is_empty() {
        return;
    }
    let Some(layout) = layout else {
        return;
    };

    // Keep original stacking order during both directions of travel.
    let corner_radius = design.radii.control * t * scale;
    let mut occlusion = PreviewOcclusion::default();
    let mut previews = Vec::with_capacity(windows.len());
    for window in windows.iter().rev() {
        let Some((cell, emphasis)) = layout.preview(window.id) else {
            continue;
        };
        let cell = preview_pixels(cell, scale);
        if cell.is_empty() {
            continue;
        }
        let source = tessera_primitives::Rect {
            origin: window.position,
            size: window.size,
        };
        // Only foreground windows can hide this shadow. Its translucent
        // halo may remain visible even when its entire caster is hidden.
        let shadow = PreviewShadow::plan(&mut occlusion, cell, emphasis, scale, t);
        let visible = if renderer.opaque_preview_root(&batch, window.id, source) {
            let visible = occlusion.preview_clips(cell);
            occlusion.cover(cell, corner_radius);
            visible
        } else {
            // Keep uploads, imports and synchronization intact.
            std::array::from_fn(|i| (i == 0).then_some(cell))
        };
        previews.push((window, cell, visible, shadow));
    }
    // Emit shadows and images in disjoint waves so consecutive unclipped
    // shadows coalesce into one instanced SDF draw instead of thrashing
    // SDF <-> IMAGE pipelines per window, while preserving exact z-order
    // whenever a foreground shadow or cell overlaps an earlier window.
    struct PlannedPreview<'a> {
        window: &'a tessera_desktop::window::Window,
        cell: tessera_primitives::Rect,
        visible: [Option<tessera_primitives::Rect>; 4],
        shadow: Option<PreviewShadow>,
    }
    let mut wave: Vec<PlannedPreview<'_>> = Vec::with_capacity(previews.len());
    let flush_wave = |wave: &mut Vec<PlannedPreview<'_>>,
                      renderer: &mut tessera_composite::Renderer| {
        for item in wave.iter() {
            if let Some(shadow) = &item.shadow {
                shadow.draw(
                    canvas,
                    item.cell,
                    corner_radius,
                    design.colors.shadow_ink.with_alpha(shadow.alpha).raw(),
                );
            }
        }
        for item in wave.drain(..) {
            for clip in item.visible.into_iter().flatten() {
                draw_vista_window(
                    canvas,
                    device,
                    renderer,
                    item.window,
                    clip,
                    &batch,
                    tessera_composite::MappedSurfaceStyle {
                        opacity: 1.0,
                        brightness: 1.0,
                        rounded_clip: item.cell,
                        corner_radius,
                    },
                );
            }
        }
    };
    for (window, cell, visible, shadow) in previews.into_iter().rev() {
        let shadow_rect = shadow.as_ref().map(|s| s.visible_bounds);
        let overlaps_wave = wave.iter().any(|prev| {
            prev.cell.intersect(cell).is_some()
                || shadow_rect.is_some_and(|sb| prev.cell.intersect(sb).is_some())
        });
        if overlaps_wave {
            flush_wave(&mut wave, renderer);
        }
        wave.push(PlannedPreview {
            window,
            cell,
            visible,
            shadow,
        });
    }
    flush_wave(&mut wave, renderer);
}

/// Snap the viewport once, before projecting its surface tree. Adjacent
/// logical edges always share a pixel edge. Clipping here would stretch
/// partially offscreen clients, so leave that to the canvas scissor.
fn preview_pixels(rect: tessera_primitives::Rect, scale: f32) -> tessera_primitives::Rect {
    let axis = |start: i32, extent: i32| {
        let pixel = |v: i64| (v as f64 * f64::from(scale)).round() as i32;
        let a = pixel(i64::from(start));
        let b = pixel(i64::from(start) + i64::from(extent));
        (a, b.saturating_sub(a))
    };
    let (x, w) = axis(rect.origin.x, rect.size.w);
    let (y, h) = axis(rect.origin.y, rect.size.h);
    tessera_primitives::Rect::new(x, y, w, h)
}

struct PreviewShadow {
    blur: f32,
    offset_y: f32,
    alpha: u8,
    visible_bounds: tessera_primitives::Rect,
    clip: Option<tessera_primitives::Rect>,
}

impl PreviewShadow {
    fn plan(
        occlusion: &mut PreviewOcclusion,
        cell: tessera_primitives::Rect,
        emphasis: f32,
        scale: f32,
        progress: f32,
    ) -> Option<Self> {
        let alpha = ((76.0 + 36.0 * emphasis) * progress).round() as u8;
        if alpha == 0 {
            return None;
        }
        let blur = (18.0 + 6.0 * emphasis) * scale;
        let offset_y = (6.0 + 3.0 * emphasis) * scale;
        // Optics emits the shifted three-sigma quad (sigma = blur / 2)
        // plus a 1.5 px fringe. Round outward on both vertical edges.
        let pad = (1.5 * blur).ceil() as i32 + 2;
        let bounds = tessera_primitives::Rect::new(
            cell.origin.x - pad,
            cell.origin.y + offset_y.floor() as i32 - pad,
            cell.size.w + 2 * pad,
            cell.size.h + 2 * pad + 1,
        );
        let visible = occlusion.visible(bounds)?;
        Some(Self {
            blur,
            offset_y,
            alpha,
            visible_bounds: visible,
            clip: (visible != bounds).then_some(visible),
        })
    }

    fn draw(
        &self,
        canvas: &optics_gfx::CanvasCommands<'_>,
        cell: tessera_primitives::Rect,
        radius: f32,
        color: u32,
    ) {
        if let Some(clip) = self.clip {
            canvas.save();
            canvas.clip_rect(
                clip.origin.x as f32,
                clip.origin.y as f32,
                clip.size.w as f32,
                clip.size.h as f32,
            );
        }
        canvas.draw_rrect_shadow(
            cell.origin.x as f32,
            cell.origin.y as f32,
            cell.size.w as f32,
            cell.size.h as f32,
            radius,
            0.0,
            0.0,
            self.offset_y,
            self.blur,
            0.0,
            color,
        );
        if self.clip.is_some() {
            canvas.restore();
        }
    }
}

/// Walk front to back. Only split cached opaque image draws.
/// Dropping covers or stopping before a split only draws additional pixels.
#[derive(Default)]
struct PreviewOcclusion {
    covers: std::collections::VecDeque<tessera_primitives::Rect>,
    pieces: Vec<tessera_primitives::Rect>,
}

impl PreviewOcclusion {
    const LIMIT: usize = 64;

    fn cover(&mut self, cell: tessera_primitives::Rect, radius: f32) {
        // A circular corner meets its diagonal at r * (1 - 1/sqrt(2))
        // from each edge. Leave one more pixel for filtered coverage.
        let inset = (radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2)).ceil() as i32 + 1;
        if cell.size.w <= 2 * inset || cell.size.h <= 2 * inset {
            return;
        }
        if self.covers.len() == Self::LIMIT {
            self.covers.pop_front();
        }
        self.covers.push_back(tessera_primitives::Rect::new(
            cell.origin.x + inset,
            cell.origin.y + inset,
            cell.size.w - 2 * inset,
            cell.size.h - 2 * inset,
        ));
    }

    // One rectangular cover leaves at most four disjoint strips. Bound
    // draw amplification to that case and split only when at least half
    // the bounding box would be wasted. Keep the original UV map per strip.
    fn preview_clips(
        &mut self,
        cell: tessera_primitives::Rect,
    ) -> [Option<tessera_primitives::Rect>; 4] {
        let Some(bounds) = self.visible(cell) else {
            return [None; 4];
        };
        let area = |r: &tessera_primitives::Rect| i64::from(r.size.w) * i64::from(r.size.h);
        if (2..=4).contains(&self.pieces.len())
            && self.pieces.iter().map(area).sum::<i64>() <= area(&bounds) / 2
        {
            return std::array::from_fn(|i| self.pieces.get(i).copied());
        }
        [Some(bounds), None, None, None]
    }

    fn visible(&mut self, cell: tessera_primitives::Rect) -> Option<tessera_primitives::Rect> {
        self.pieces.clear();
        self.pieces.push(cell);
        for &cover in self.covers.iter().rev() {
            if cell.intersect(cover).is_none() {
                continue;
            }
            for i in (0..self.pieces.len()).rev() {
                let piece = self.pieces[i];
                if piece.intersect(cover).is_some() {
                    if self.pieces.len() + 3 > Self::LIMIT {
                        self.pieces.clear();
                        return Some(cell);
                    }
                    self.pieces.swap_remove(i);
                    piece.subtract_into(cover, &mut self.pieces);
                }
            }
            if self.pieces.is_empty() {
                return None;
            }
        }
        self.pieces.iter().copied().reduce(|a, b| a.union(b))
    }
}

/// The scissor and rounded image clip belong to one surface tree. A shared
/// clip across a workspace can extend a client's edge pixels over its peers.
fn draw_vista_window(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    window: &tessera_desktop::window::Window,
    visible: tessera_primitives::Rect,
    batch: &tessera_composite::PreviewSurfaces<'_>,
    style: tessera_composite::MappedSurfaceStyle,
) {
    let cell = style.rounded_clip;
    let target_id = window.id;
    // Layout has already fitted the window. Refitting the rounded dimensions
    // can shrink one edge and leave a gap between adjacent subsurfaces.
    let source = tessera_primitives::Rect {
        origin: window.position,
        size: window.size,
    };
    let map = |_, natural| tessera_shell::layout::vista::project_to_viewport(source, cell, natural);
    if visible == cell && renderer.is_single_surface_preview(batch, target_id) {
        renderer.draw_preview_window(device, canvas, batch, target_id, &map, style);
    } else {
        canvas.save();
        canvas.clip_rect(
            visible.origin.x as f32,
            visible.origin.y as f32,
            visible.size.w as f32,
            visible.size.h as f32,
        );
        renderer.draw_preview_window(device, canvas, batch, target_id, &map, style);
        canvas.restore();
    }
}

/// Workspace rail miniatures: each workspace of the output drawn live into
/// its top-rail tile using the shared `tessera_shell::layout::vista` geometry, so
/// the chrome's tile frames, captions, and hit-testing line up. A tile is
/// clipped to its rounded rect so miniature surface trees never spill into
/// neighbouring tiles.
fn draw_workspace_rail_tiles(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    wallpaper: Option<&wallpaper::Wallpaper>,
    all: &[tessera_desktop::window::Window],
    output: &tessera_desktop::workspace::OutputSnapshot,
    membership: &std::collections::HashMap<tessera_primitives::WindowId, usize>,
    batch: &tessera_composite::PreviewSurfaces<'_>,
    display: tessera_primitives::Rect,
    design: &tessera_design::Design,
    scale: f32,
    progress: f32,
) {
    let tiles = tessera_shell::layout::vista::rail(display, output.workspaces.len());
    if tiles.is_empty() {
        return;
    }
    use tessera_primitives::Rect;
    use tessera_shell::layout::vista::{project_to_viewport, tile_content};
    let source = server
        .output_infos()
        .iter()
        .find(|info| info.connector == output.connector)
        .map_or_else(
            || server.output_logical_rect(),
            |info| info.geometry.logical_rect(),
        );
    // Membership selects a tile. The live scene determines stacking.
    let tiles: Vec<_> = tiles
        .into_iter()
        .map(|slot| preview_pixels(tile_content(slot), scale))
        .collect();
    let mut stacks = vec![Vec::new(); tiles.len()];
    for window in all.iter().filter(|w| !w.minimized) {
        let Some(&index) = membership.get(&window.id) else {
            continue;
        };
        let rect = Rect {
            origin: window.position,
            size: window.size,
        };
        let tile = tiles[index];
        let Some(clip) = project_to_viewport(source, tile, rect).intersect(tile) else {
            continue;
        };
        stacks[index].push((window.id, clip));
    }
    for (stack, tile) in stacks.into_iter().zip(tiles) {
        if tile.is_empty() {
            continue;
        }
        // Let the desktop backdrop show through, including on empty workspaces.
        canvas.fill_rrect(
            tile.origin.x as f32,
            tile.origin.y as f32,
            tile.size.w as f32,
            tile.size.h as f32,
            design.radii.menu_item * scale,
            0.0,
            design
                .colors
                .application_text
                .with_alpha((14.0 * progress) as u8)
                .raw(),
        );
        if let Some(wallpaper) = wallpaper {
            wallpaper.draw_cover_preview(
                canvas,
                (
                    tile.origin.x as f32,
                    tile.origin.y as f32,
                    tile.size.w as f32,
                    tile.size.h as f32,
                ),
                design.radii.menu_item * scale,
                progress * 0.8,
            );
        }
        let map = |_, natural| project_to_viewport(source, tile, natural);
        for (id, clip) in stack {
            canvas.save();
            canvas.clip_rect(
                clip.origin.x as f32,
                clip.origin.y as f32,
                clip.size.w as f32,
                clip.size.h as f32,
            );
            renderer.draw_preview_window(
                device,
                canvas,
                batch,
                id,
                &map,
                tessera_composite::MappedSurfaceStyle {
                    opacity: progress,
                    brightness: 1.0,
                    rounded_clip: tile,
                    corner_radius: design.radii.menu_item * scale,
                },
            );
            canvas.restore();
        }
    }
}

/// Super+Tab scene: preserve the live desktop underneath a dim scrim, then
/// paint every visible window again into the shared horizontal preview strip.
/// Shell chrome draws labels and the selected-card border over these targets.
pub(super) fn draw_window_switcher_scrim(
    canvas: &optics_gfx::CanvasCommands<'_>,
    logical_size: (u32, u32),
    scale: f32,
    presentation: &tessera_shell::component::WindowSwitcherPresentation,
    scheme: tessera_desktop::settings::ColorScheme,
) {
    let scrim_alpha = (145.0 * presentation.visibility.clamp(0.0, 1.0)).round() as u8;
    let (scrim_r, scrim_g, scrim_b) = window_switcher_scrim(scheme);
    canvas.save();
    canvas.fill_rect(
        0.0,
        0.0,
        logical_size.0 as f32 * scale,
        logical_size.1 as f32 * scale,
        optics_gfx::rgba(scrim_r, scrim_g, scrim_b, scrim_alpha),
    );
    canvas.restore();
}

pub(super) fn draw_window_switcher_cards(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    windows: &[tessera_desktop::window::Window],
    scale: f32,
    presentation: &tessera_shell::component::WindowSwitcherPresentation,
) {
    if windows.is_empty() || presentation.visibility <= 0.001 {
        return;
    }
    canvas.save();
    if scale != 1.0 {
        canvas.scale(scale, scale);
    }
    canvas.clip_rect(
        presentation.panel.origin.x as f32,
        presentation.panel.origin.y as f32,
        presentation.panel.size.w as f32,
        presentation.panel.size.h as f32,
    );
    for card in &presentation.cards {
        let Some(window) = windows.iter().find(|window| window.id == card.window) else {
            continue;
        };
        let target_set: std::collections::HashSet<_> = [card.window].into_iter().collect();
        let shm = server.client_preview_frames_for(&target_set);
        let dmabuf = server.client_preview_dmabuf_frames_for(&target_set);
        let surface_order = server.client_preview_frame_order_for(&target_set);
        let brightness = tessera_shell::component::preview::content_brightness(
            presentation.selected,
            card.window,
            presentation.inactive_content_brightness,
        );
        draw_preview_card_scene(
            canvas,
            device,
            renderer,
            &surface_order,
            &shm,
            &dmabuf,
            window,
            card,
            presentation.visibility,
            brightness,
        );
    }
    canvas.restore();
}

fn draw_preview_card_scene(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    surface_order: &[usize],
    shm: &[tessera_primitives::SurfacePixels<'_>],
    dmabuf: &[tessera_primitives::SurfaceDmabuf],
    window: &tessera_desktop::window::Window,
    card: &tessera_shell::component::PreviewCard,
    opacity: f32,
    brightness: f32,
) {
    let cell = tessera_shell::layout::vista::fit(card.geometry.preview, window.size);
    let base = window.position;
    let window_size = window.size;
    let target = window.id;
    let map = move |id: Option<tessera_desktop::window::WindowId>,
                    natural: tessera_primitives::Rect| {
        if id != Some(target) {
            return tessera_primitives::Rect::new(-100_000, -100_000, 1, 1);
        }
        let factor = (cell.size.w as f32 / window_size.w.max(1) as f32)
            .min(cell.size.h as f32 / window_size.h.max(1) as f32);
        let remap = |value: i32, origin: i32| (value - origin) as f32 * factor;
        tessera_primitives::Rect::new(
            cell.origin.x + remap(natural.origin.x, base.x).round() as i32,
            cell.origin.y + remap(natural.origin.y, base.y).round() as i32,
            (natural.size.w as f32 * factor).round().max(1.0) as i32,
            (natural.size.h as f32 * factor).round().max(1.0) as i32,
        )
    };
    canvas.save();
    canvas.clip_rect(
        card.geometry.preview.origin.x as f32,
        card.geometry.preview.origin.y as f32,
        card.geometry.preview.size.w as f32,
        card.geometry.preview.size.h as f32,
    );
    renderer.draw_surfaces_ordered_mapped_with_style(
        device,
        canvas,
        surface_order,
        shm,
        dmabuf,
        &map,
        tessera_composite::MappedSurfaceStyle {
            opacity: opacity.clamp(0.0, 1.0),
            brightness: brightness.clamp(0.0, 1.0),
            rounded_clip: card.geometry.preview,
            corner_radius: card.corner_radius,
        },
    );
    canvas.restore();
}

/// Software cursor for direct KMS, sourced exclusively from the XDG cursor
/// theme (`$XCURSOR_THEME`/`$XCURSOR_SIZE`, inheritance included) via
/// [`cursor::CursorCache`].
/// Client-provided cursor surfaces are already composited by `tessera-server`;
/// this covers the cursor-shape protocol and compositor-owned cursors.
pub(super) fn draw_software_cursor(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    cache: &mut cursor::CursorCache,
    position: (f32, f32),
    shape: u32,
    scale: f32,
) {
    if let Some(cursor) = cache.get(device, shape, scale) {
        canvas.save();
        canvas.scale(scale, scale);
        let inv = 1.0 / scale.max(0.25);
        canvas.draw_image(
            &cursor.image,
            position.0 - cursor.xhot * inv,
            position.1 - cursor.yhot * inv,
            cursor.width * inv,
            cursor.height * inv,
        );
        canvas.restore();
    }
}

#[cfg(test)]
mod tests;
