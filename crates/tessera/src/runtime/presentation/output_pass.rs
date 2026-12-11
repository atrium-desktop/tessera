use super::*;

impl CompositorRuntime<'_> {
    /// Synchronize server model snapshots (windows, global window strip,
    /// workspaces, outputs, and Interaction Domains) into the shell and IPC
    /// mirror before `Shell::prepare_frame`, `assess_frame_damage`, and
    /// `plan_output_layers` run.
    ///
    /// Does not mutate `self.last_*` revision baselines — `assess_frame_damage`
    /// consumes the delta to flag full scene/backdrop damage and then advances
    /// those baselines for both direct-scanout and composited frames.
    pub(in crate::runtime) fn sync_shell_and_ipc_snapshots(&mut self) {
        // Resolve presentation ownership before anything else in the frame
        // (ADR-0183). Chrome is told before it receives the window snapshot, so
        // a Dock released from ownership recomputes its obscuration against a
        // verdict that is already current. The verdict is scanned exactly once
        // and every consumer below reads `self.space_use`.
        self.space_use = self.server.space_use();
        if self.published_space_use != Some(self.space_use) {
            log::debug!(
                "space_use: {:?} -> {:?}",
                self.published_space_use,
                self.space_use
            );
            let was_composing = self.shell.requires_composition();
            self.published_space_use = Some(self.space_use);
            self.shell.set_space_use(self.space_use);
            // Only flag compositor chrome damage when compositor-owned chrome
            // actually stood down or came up; out-of-process `tessera-shell`
            // panels (Dock, HUD) carry their own Wayland surface damage.
            if was_composing || self.shell.requires_composition() {
                self.damage.mark_chrome_dirty();
            }
            if let Some(s) = self.ipc.as_ref() {
                s.broadcast(tessera_protocol::Event::SpaceUseChanged {
                    state: self.space_use,
                });
            }
        }
        // One derivation of each window set, shared by every consumer in this
        // frame. `windows` is the visible set (chrome, IPC, damage, and the
        // presentation-group plan all read it); `all_windows` is the
        // workspace-global set the dock's running strip and window capture read.
        //
        // The derivation answers *what changed* as a `Scope`, and each consumer
        // asks its own question of it: a window drag must repaint and recompose
        // (`placement`), must not rebuild the chrome scene (`chrome()`), and must
        // not wake IPC subscribers (`ipc_event()`).
        //
        // Nothing is cloned for a consumer that does not need it. An unchanged
        // set publishes nothing; a placement-only change publishes nothing but
        // still hands chrome the new coordinates it lays windows out from.
        let next_windows = self.server.derive_visible_windows(Some(&self.windows));
        let next_all_windows = self.server.derive_all_windows(Some(&self.all_windows));
        if next_windows.scope.membership
            && log::log_enabled!(target: "tessera::cpu_frame", log::Level::Trace)
        {
            log::trace!(target: "tessera::cpu_frame", "stage=window_membership previous={} current={} shell_composes={}",
                self.windows.windows.len(), next_windows.windows.len(), self.shell.requires_composition());
        }
        // With a single ordinary window there can be no surviving pair whose
        // stacking order changed. Its children and popups track their own
        // old/new surface bounds. Include its outer decoration explicitly.
        self.damage.isolated_window_change =
            damage::isolated_window_bounds(&self.windows.windows, &next_windows.windows).and_then(
                |bounds| {
                    Some((
                        bounds,
                        self.shell.painted_regions(self.input_acc.display_size)?,
                    ))
                },
            );
        let window_scope = next_windows.scope;
        if window_scope.ipc_snapshot() {
            self.live.set_windows(next_windows.windows.clone());
        }
        if window_scope.chrome() {
            self.shell
                .set_windows(next_windows.windows.clone(), true, window_scope.membership);
        } else if window_scope.placement {
            // The coordinates changed and nothing chrome paints did: hand over
            // the new placement for hit-testing and hit-region work without
            // invalidating a scene that cannot depend on it.
            self.shell
                .set_windows(next_windows.windows.clone(), false, false);
        }
        let all_scope = next_all_windows.scope;
        if !all_scope.is_empty() {
            self.live.set_all_windows(next_all_windows.windows.clone());
            self.live
                .set_window_owner_pids(self.server.window_owner_pids());
            self.shell.set_all_windows(
                next_all_windows.windows.clone(),
                all_scope.chrome(),
                all_scope.membership,
            );
        }
        if (window_scope.ipc_event() || all_scope.ipc_event())
            && let Some(s) = self.ipc.as_ref()
        {
            s.broadcast(tessera_protocol::Event::WindowsChanged);
        }
        self.windows = next_windows;
        self.all_windows = next_all_windows;
        let ws_sig = self.server.workspace_signature();
        if self.last_ws_sig != Some(ws_sig) {
            let ws_snap = self.server.workspace_snapshot();
            let active: Vec<_> = ws_snap.outputs.iter().map(|o| (o.id, o.current)).collect();
            if self.damage.active_workspaces != active {
                self.damage.isolated_window_change = None;
                self.damage.active_workspaces = active;
            }
            self.live.set_workspaces(ws_snap.clone());
            self.shell.set_workspaces(ws_snap);
            if let Some(s) = self.ipc.as_ref() {
                s.broadcast(tessera_protocol::Event::WorkspaceChanged);
            }
        }
        let outputs_revision = self.server.outputs_revision();
        if self.last_outputs_revision != Some(outputs_revision) {
            let output_snapshot = self.server.output_infos_owned();
            self.live.set_outputs(output_snapshot.clone());
            let display_changed = self.probes.system_status.display.configurable
                != (self.host.name() == "drm")
                || self.probes.system_status.display.outputs != output_snapshot;
            if display_changed {
                self.probes.system_status.display.configurable = self.host.name() == "drm";
                self.probes.system_status.display.outputs = output_snapshot;
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
            }
        }
        let interaction_domain_revision = self.server.interaction_domain_revision();
        if self.interaction_domains.last_interaction_domain_revision
            != Some(interaction_domain_revision)
        {
            let interaction_domain_snapshot = self.server.interaction_domain_snapshot();
            let human_only = interaction_domain_snapshot
                .interaction_domains
                .iter()
                .all(|domain| {
                    domain.kind
                        == tessera_authority::interaction_domain::InteractionDomainKind::Human
                });
            if !self.damage.human_only_domains || !human_only {
                self.damage.isolated_window_change = None;
            }
            self.damage.human_only_domains = human_only;
            self.live
                .set_interaction_domains(interaction_domain_snapshot.clone());
            self.shell
                .set_interaction_domains(interaction_domain_snapshot);
            if let Some(s) = self.ipc.as_ref() {
                s.broadcast(tessera_protocol::Event::InteractionDomainsChanged {
                    revision: interaction_domain_revision,
                });
            }
        }
    }
}

pub(in crate::runtime) fn capture_cursor_snapshot(
    device: &optics_gfx::Device,
    cache: &mut cursor::CursorCache,
    position: (f32, f32),
    shape: u32,
    scale: f32,
) -> Option<CaptureCursor> {
    cache.get(device, shape, scale).map(|loaded| CaptureCursor {
        x: (position.0 * scale - loaded.xhot).round() as i32,
        y: (position.1 * scale - loaded.yhot).round() as i32,
        width: loaded.width.round().max(1.0) as u32,
        height: loaded.height.round().max(1.0) as u32,
        bgra: std::sync::Arc::clone(&loaded.pixels),
    })
}

#[allow(clippy::too_many_arguments)]
/// Whether any physical output currently has an active mirror target.
///
/// Only mirror targets lack an independent KMS cursor plane; single-output and
/// extended DRM targets own hardware cursor planes and stay eligible for the
/// zero-GPU cursor-only commit path.
pub(in crate::runtime) fn has_active_mirror_target(
    outputs: &[tessera_desktop::output::OutputInfo],
    has_target: impl Fn(&str) -> bool,
) -> bool {
    outputs
        .iter()
        .any(|output| output.role.is_mirror() && has_target(&output.connector))
}

pub(in crate::runtime) fn begin_desktop_output<'c, 'surface>(
    canvas: &'c mut optics_gfx::Canvas,
    device: &optics_gfx::Device,
    frame: &'c mut optics_gfx::Frame<'surface>,
    wallpaper: &mut Option<wallpaper::Wallpaper>,
    logical_size: (u32, u32),
    scale: f32,
    clear: u32,
    damage: Vec<optics_gfx::CanvasRenderArea>,
    model_active: bool,
    wallpaper_occluded: bool,
) -> Result<optics_gfx::CanvasSession<'c, &'c mut optics_gfx::Frame<'surface>>, optics_gfx::Error> {
    if model_active {
        let s = canvas.begin_session(
            &mut *frame,
            optics_gfx::CanvasPassOptions {
                clear: Some(clear),
                damage: damage.clone(),
            },
        )?;
        if !wallpaper_occluded {
            draw_wallpaper_background(&s, device, wallpaper, logical_size, scale);
        }
        s.end()?;
        if let Some(w) = wallpaper.as_mut() {
            w.draw_model(device, frame);
        }
        canvas.begin_session(
            frame,
            optics_gfx::CanvasPassOptions {
                clear: None,
                damage,
            },
        )
    } else {
        let s = canvas.begin_session(
            frame,
            optics_gfx::CanvasPassOptions {
                clear: Some(clear),
                damage,
            },
        )?;
        if !wallpaper_occluded {
            draw_wallpaper_background(&s, device, wallpaper, logical_size, scale);
        }
        Ok(s)
    }
}

/// Open a desktop pass into a transformed output's upright composition image
/// (ADR-0273) and paint the wallpaper background into it. The 3D model
/// wallpaper draws straight into a frame's own target, so a transformed
/// output shows the 2D background instead.
#[allow(clippy::too_many_arguments)]
pub(in crate::runtime) fn begin_desktop_output_into_image<'c, 'borrow, 'surface>(
    canvas: &'c mut optics_gfx::Canvas,
    device: &optics_gfx::Device,
    target: optics_gfx::ImageTarget<'borrow, 'surface>,
    wallpaper: &mut Option<wallpaper::Wallpaper>,
    logical_size: (u32, u32),
    scale: f32,
    clear: u32,
    damage: Vec<optics_gfx::CanvasRenderArea>,
    wallpaper_occluded: bool,
) -> Result<
    optics_gfx::CanvasSession<'c, optics_gfx::ImageTarget<'borrow, 'surface>>,
    optics_gfx::Error,
> {
    let session = canvas.begin_session(
        target,
        optics_gfx::CanvasPassOptions {
            clear: Some(clear),
            damage,
        },
    )?;
    if !wallpaper_occluded {
        draw_wallpaper_background(&session, device, wallpaper, logical_size, scale);
    }
    Ok(session)
}
