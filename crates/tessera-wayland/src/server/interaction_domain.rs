use crate::*;

impl Server {
    /// Point-in-time authority state for the shell and IPC layers.
    pub fn interaction_domain_snapshot(&self) -> InteractionDomainSnapshot {
        self.state.authority.snapshot()
    }

    /// Current authority model revision. Cheap alternative to
    /// [`Self::interaction_domain_snapshot`] for per-frame change detection: the frame
    /// loop rebuilds the owned snapshot only when this moves.
    pub fn interaction_domain_revision(&self) -> u64 {
        self.state.authority.revision()
    }

    /// Prepare a capability listener for one compositor-mediated Interaction Domain launch.
    ///
    /// The randomized host pathname exists only while bubblewrap installs a
    /// bind mount of the socket inode. [`Self::activate_interaction_domain_portal`] refuses
    /// the portal until the launcher has removed that ambient pathname.
    pub fn prepare_interaction_domain_portal(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Result<InteractionDomainPortal, InteractionDomainRuntimeError> {
        let record = self
            .state
            .authority
            .interaction_domain(interaction_domain)
            .ok_or(InteractionDomainError::UnknownInteractionDomain(
                interaction_domain,
            ))?;
        if record.state != tessera_authority::interaction_domain::InteractionDomainState::Active {
            return Err(
                InteractionDomainError::InteractionDomainNotActive(interaction_domain).into(),
            );
        }

        let base = self
            .runtime_dir
            .as_deref()
            .map(|directory| directory.join("tessera-portals"))
            .ok_or_else(|| {
                InteractionDomainRuntimeError::Portal(
                    "runtime directory was not injected; the composition root must call \
                     Server::set_runtime_dir before launching interaction domain portals"
                        .into(),
                )
            })?;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&base)
            .map_err(|error| InteractionDomainRuntimeError::Portal(error.to_string()))?;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| InteractionDomainRuntimeError::Portal(error.to_string()))?;

        let mut last_error = None;
        for _ in 0..8 {
            let token = random_portal_token()
                .map_err(|error| InteractionDomainRuntimeError::Portal(error.to_string()))?;
            let directory = base.join(format!(
                "interaction_domain-{}-{token}",
                interaction_domain.0
            ));
            match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_error = Some(error);
                    continue;
                }
                Err(error) => return Err(InteractionDomainRuntimeError::Portal(error.to_string())),
            }
            let path = directory.join("wayland");
            let listener = match UnixListener::bind(&path) {
                Ok(listener) => listener,
                Err(error) => {
                    let _ = std::fs::remove_dir(&directory);
                    return Err(InteractionDomainRuntimeError::Portal(error.to_string()));
                }
            };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|error| InteractionDomainRuntimeError::Portal(error.to_string()))?;
            listener
                .set_nonblocking(true)
                .map_err(|error| InteractionDomainRuntimeError::Portal(error.to_string()))?;
            return Ok(InteractionDomainPortal {
                interaction_domain,
                path,
                listener,
            });
        }
        Err(InteractionDomainRuntimeError::Portal(format!(
            "could not allocate a unique portal path: {}",
            last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "random-name collision".into())
        )))
    }

    /// Activate a portal after bubblewrap has made its socket inode private to
    /// the sandbox mount namespace.
    pub fn activate_interaction_domain_portal(
        &mut self,
        portal: InteractionDomainPortal,
    ) -> Result<(), InteractionDomainRuntimeError> {
        let record = self
            .state
            .authority
            .interaction_domain(portal.interaction_domain)
            .ok_or(InteractionDomainError::UnknownInteractionDomain(
                portal.interaction_domain,
            ))?;
        if record.state != tessera_authority::interaction_domain::InteractionDomainState::Active {
            return Err(InteractionDomainError::InteractionDomainNotActive(
                portal.interaction_domain,
            )
            .into());
        }
        if portal.path.exists() {
            return Err(InteractionDomainRuntimeError::Portal(
                "sandbox launch gate did not remove the ambient portal path".into(),
            ));
        }
        self.interaction_domain_portals.push(portal);
        Ok(())
    }

    /// Subsequent sandbox clients of this domain share one human-visible
    /// workspace. The domain seat and directed output remain independent.
    pub fn reserve_interaction_domain_workspace(&mut self, domain: InteractionDomainId) {
        self.state.domain_workspaces.entry(domain).or_default();
    }

    pub(crate) fn accept_interaction_domain_portal_clients(&mut self) {
        for portal in &self.interaction_domain_portals {
            loop {
                let (stream, _) = match portal.listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => {
                        log::warn!(
                            "InteractionDomain {} portal accept failed: {error}",
                            portal.interaction_domain.0
                        );
                        break;
                    }
                };
                if let Err(error) = super::lifecycle::attach_client(
                    &mut self.state,
                    stream,
                    Some(portal.interaction_domain),
                ) {
                    log::warn!(
                        "InteractionDomain {} portal client was rejected: {error}",
                        portal.interaction_domain.0,
                    );
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn interaction_domain_portal_count(&self) -> usize {
        self.interaction_domain_portals.len()
    }

    pub fn configure_interaction_domain_output(
        &mut self,
        interaction_domain: InteractionDomainId,
        output: VirtualOutput,
    ) -> Result<(), InteractionDomainRuntimeError> {
        self.state
            .authority
            .configure_virtual_output(interaction_domain, output)?;
        unsafe {
            update_interaction_domain_output_global(self.state.as_mut(), interaction_domain, output)
        };
        self.layout_virtual_interaction_domain(interaction_domain)?;
        Ok(())
    }

    pub fn interaction_domain_output(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Option<VirtualOutput> {
        match self
            .state
            .authority
            .interaction_domain(interaction_domain)?
            .presentation
        {
            PresentationTarget::Virtual { output } => Some(output),
            _ => None,
        }
    }

    /// Window layout metadata corresponding to the directed Interaction Domain render.
    pub fn interaction_domain_window_placements(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Vec<tessera_authority::interaction_domain::InteractionDomainWindowPlacement> {
        let mut placements = self
            .state
            .interaction_domain_placements
            .iter()
            .filter_map(|((placement_interaction_domain, window), output_rect)| {
                if *placement_interaction_domain != interaction_domain
                    || !self
                        .state
                        .authority
                        .interaction_domain_observes_window(interaction_domain, *window)
                {
                    return None;
                }
                let rec = self.find_surface_by_window_id(*window);
                if rec.is_null() || unsafe { !(*rec).mapped || (*rec).window.minimized } {
                    return None;
                }
                let surface_size = unsafe {
                    if (*rec).window.size.w > 0 && (*rec).window.size.h > 0 {
                        (*rec).window.size
                    } else {
                        surface_logical_size(&*rec)
                    }
                };
                (surface_size.w > 0 && surface_size.h > 0).then_some(
                    tessera_authority::interaction_domain::InteractionDomainWindowPlacement {
                        window: *window,
                        output_rect: *output_rect,
                        surface_size,
                    },
                )
            })
            .collect::<Vec<_>>();
        placements.sort_by_key(|placement| placement.window);
        placements
    }

    /// Build the window observation snapshot the compositor proves from its own model.
    pub fn interaction_domain_observation_snapshot(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Result<tessera_authority::authority::ObservationSnapshot, InteractionDomainRuntimeError>
    {
        const MAX_OBSERVED_WINDOWS: usize = 1_024;
        const MAX_WINDOW_LABEL_BYTES: usize = 1_024;
        use tessera_authority::authority::{ObservationSnapshot, ObservedWindow};

        let authority = self.interaction_domain_snapshot();
        let interaction_domain_record = authority
            .interaction_domains
            .iter()
            .find(|candidate| candidate.id == interaction_domain)
            .ok_or(InteractionDomainError::UnknownInteractionDomain(
                interaction_domain,
            ))?;
        if interaction_domain_record.state
            != tessera_authority::interaction_domain::InteractionDomainState::Active
        {
            return Err(
                InteractionDomainError::InteractionDomainNotActive(interaction_domain).into(),
            );
        }
        let seats = authority
            .seats
            .iter()
            .filter(|seat| seat.interaction_domain == interaction_domain && seat.enabled)
            .collect::<Vec<_>>();
        let placements = self.interaction_domain_window_placements(interaction_domain);
        if placements.len() > MAX_OBSERVED_WINDOWS {
            return Err(
                InteractionDomainRuntimeError::AccessibilityObservationTooLarge {
                    limit: MAX_OBSERVED_WINDOWS,
                },
            );
        }
        let bounded_label = |value: Option<String>| {
            value.map(|mut value| {
                if value.len() > MAX_WINDOW_LABEL_BYTES {
                    let mut end = MAX_WINDOW_LABEL_BYTES;
                    while !value.is_char_boundary(end) {
                        end -= 1;
                    }
                    value.truncate(end);
                }
                value
            })
        };
        let mut windows = Vec::with_capacity(placements.len());
        for placement in placements {
            let rec = self.find_surface_by_window_id(placement.window);
            if rec.is_null() {
                continue;
            }
            let window = unsafe { (*rec).window.clone() };
            // One observed window represents its complete Wayland
            // surface tree. Fold every descendant generation into the
            // revision so a subsurface or popup commit invalidates an older
            // observation just like a root-buffer commit.
            let content_revision = self.state.surfaces.iter().enumerate().fold(
                0xcbf29ce484222325u64,
                |revision, (index, surface)| {
                    if surface.is_null() || unsafe { surface_root_toplevel(*surface) } != rec {
                        return revision;
                    }
                    let surface = unsafe { &**surface };
                    let word = surface.generation
                        ^ surface.state_generation.rotate_left(41)
                        ^ (index as u64).rotate_left(17)
                        ^ (surface.mapped as u64).rotate_left(31)
                        ^ (surface.width as u64).rotate_left(7)
                        ^ (surface.height as u64).rotate_left(23);
                    revision.wrapping_mul(0x100000001b3) ^ word
                },
            );
            let controlled = authority.interaction_groups.iter().any(|group| {
                group.control_interaction_domain == interaction_domain
                    && group.windows.contains(&placement.window)
            });
            let focused = seats
                .iter()
                .any(|seat| self.seat_focuses_window(seat.id, placement.window));
            let app_id = bounded_label(window.app_id);
            windows.push(ObservedWindow {
                id: placement.window,
                app_id,
                title: bounded_label(window.title),
                bounds: placement.output_rect,
                local_size: placement.surface_size,
                visible: true,
                focused,
                enabled: controlled && !seats.is_empty(),
                minimized: window.minimized,
                read_only: !controlled,
                revision: content_revision,
            });
        }
        windows.sort_by_key(|window| window.id);
        Ok(ObservationSnapshot {
            interaction_domain,
            authority_revision: authority.revision,
            windows,
        })
    }

    /// Capture the immutable per-surface directed-scene facts for `interaction_domain`
    /// at the exact observation/capture point (ADR-0300).
    pub fn interaction_domain_directed_scene_snapshot(
        &self,
        interaction_domain: InteractionDomainId,
        mapping: Option<tessera_authority::authority::CaptureImageMapping>,
    ) -> tessera_authority::authority::DirectedSceneSnapshot {
        use tessera_authority::authority::{DirectedSceneSnapshot, ObservedSurfaceRecord};

        let mut records = Vec::new();
        let ordered = self.interaction_domain_client_surface_frame_order(interaction_domain);
        for (z_order, surface_id) in ordered.into_iter().enumerate() {
            let Some(&ptr) = self
                .state
                .surfaces
                .iter()
                .find(|&&s| !s.is_null() && unsafe { (*s).resource as usize } == surface_id)
            else {
                continue;
            };
            let rec = unsafe { &*ptr };
            if !rec.mapped {
                continue;
            }
            let root = unsafe { surface_root_toplevel(ptr) };
            if root.is_null() {
                continue;
            }
            let root_rec = unsafe { &*root };
            let root_window = root_rec.window.id;
            let Some(placement) = self
                .state
                .interaction_domain_placements
                .get(&(interaction_domain, root_window))
                .copied()
            else {
                continue;
            };
            let root_size = if root_rec.window.size.w > 0 && root_rec.window.size.h > 0 {
                root_rec.window.size
            } else {
                surface_logical_size(root_rec)
            };
            let logical_size = surface_logical_size(rec);
            if logical_size.w <= 0 || logical_size.h <= 0 || root_size.w <= 0 || root_size.h <= 0 {
                continue;
            }
            let local_origin = tessera_primitives::Point {
                x: rec.position.x.saturating_sub(root_rec.position.x),
                y: rec.position.y.saturating_sub(root_rec.position.y),
            };
            let scale_x = placement.size.w as f64 / root_size.w as f64;
            let scale_y = placement.size.h as f64 / root_size.h as f64;
            let ox = placement.origin.x + (local_origin.x as f64 * scale_x).round() as i32;
            let oy = placement.origin.y + (local_origin.y as f64 * scale_y).round() as i32;
            let ow = ((logical_size.w as f64 * scale_x).round() as i32).max(1);
            let oh = ((logical_size.h as f64 * scale_y).round() as i32).max(1);

            let (has_custom_input_region, input_region_rects) = match &rec.input_region {
                Some(rects) => (true, rects.clone()),
                None => (false, Vec::new()),
            };

            records.push(ObservedSurfaceRecord {
                surface_id: rec.resource as usize as u64,
                root_window,
                is_popup: !rec.xdg_popup.is_null(),
                output_rect: tessera_primitives::Rect::new(ox, oy, ow, oh),
                local_origin,
                logical_size,
                content_generation: rec.generation,
                state_generation: rec.state_generation,
                has_custom_input_region,
                input_region_rects,
                z_order: z_order as u32,
            });
        }

        let active_popup_grab = self
            .interaction_domain_seat_ids(interaction_domain)
            .ok()
            .into_iter()
            .flatten()
            .find_map(|seat| {
                self.state.surfaces.iter().rev().find_map(|s| {
                    if s.is_null() {
                        return None;
                    }
                    let rec = unsafe { &**s };
                    (rec.mapped && rec.popup_grabbed && rec.popup_grab_seat == Some(seat))
                        .then_some(rec.resource as usize as u64)
                })
            });

        DirectedSceneSnapshot {
            mapping,
            surfaces: records,
            active_popup_grab,
        }
    }

    /// Create an independently advertised agent seat and its authority interaction domain.
    ///
    /// The XKB state is prepared before the authority mutation. If advertising
    /// the Wayland global fails, the new interaction domain is immediately revoked so no
    /// active-but-unreachable authority survives the failed operation.
    pub fn create_agent_interaction_domain(
        &mut self,
        label: impl Into<String>,
        capabilities: SeatCapabilities,
    ) -> Result<InteractionDomainBundle, InteractionDomainRuntimeError> {
        self.create_agent_interaction_domain_for_subject(label, capabilities, None)
    }

    /// Create an agent Interaction Domain and bind it to the authenticated IPC subject
    /// that requested it. The subject comes from compositor-owned connection
    /// state, never from the Interaction Domain action payload.
    pub fn create_agent_interaction_domain_for_subject(
        &mut self,
        label: impl Into<String>,
        capabilities: SeatCapabilities,
        subject: Option<String>,
    ) -> Result<InteractionDomainBundle, InteractionDomainRuntimeError> {
        let keyboard = if capabilities.keyboard {
            Some(
                keyboard::Keyboard::new()
                    .map_err(|error| InteractionDomainRuntimeError::Keyboard(error.to_string()))?,
            )
        } else {
            None
        };
        let bundle = self
            .state
            .authority
            .create_agent_interaction_domain_for_subject(label, capabilities, subject);
        let mut runtime = Box::new(SeatRuntime::new(
            bundle.seat,
            bundle.interaction_domain,
            bundle.principal,
            capabilities,
        ));
        runtime.keyboard = keyboard;
        self.state.insert_extra_seat(bundle.seat, runtime);

        let global = unsafe { create_seat_global(self.state.as_mut(), bundle.seat) };
        if global.is_null() {
            if let Err(error) = self
                .state
                .authority
                .revoke_interaction_domain(bundle.interaction_domain, HUMAN_INTERACTION_DOMAIN)
            {
                log::error!(
                    "[interaction_domain] failed to roll back new agent domain {:?}: {error}",
                    bundle.interaction_domain
                );
                debug_assert!(
                    false,
                    "new agent interaction_domain must be revocable: {error}"
                );
            }
            self.state.remove_extra_seat(bundle.seat);
            return Err(InteractionDomainRuntimeError::SeatGlobal);
        }
        let Some(output) = self.interaction_domain_output(bundle.interaction_domain) else {
            log::error!(
                "[interaction_domain] new agent domain {:?} missing virtual output",
                bundle.interaction_domain
            );
            debug_assert!(
                false,
                "new agent interaction_domain must have a virtual output"
            );
            let _ =
                self.revoke_interaction_domain(bundle.interaction_domain, HUMAN_INTERACTION_DOMAIN);
            return Err(InteractionDomainRuntimeError::OutputGlobal);
        };
        if !unsafe {
            create_interaction_domain_output_global(
                self.state.as_mut(),
                bundle.interaction_domain,
                output,
            )
        } {
            let _ =
                self.revoke_interaction_domain(bundle.interaction_domain, HUMAN_INTERACTION_DOMAIN);
            return Err(InteractionDomainRuntimeError::OutputGlobal);
        }
        debug_assert!(self.state.authority.validate().is_ok());
        Ok(bundle)
    }

    /// Stop all input delivery from an interaction domain while preserving its identity and
    /// transferable window authority for a later resume.
    pub fn pause_interaction_domain(
        &mut self,
        interaction_domain: InteractionDomainId,
    ) -> Result<(), InteractionDomainRuntimeError> {
        let seat_ids = self.interaction_domain_seat_ids(interaction_domain)?;
        self.state
            .authority
            .pause_interaction_domain(interaction_domain)?;
        for seat in seat_ids {
            self.quiesce_seat(seat);
            self.publish_seat_capabilities(seat);
        }
        Ok(())
    }

    /// Resume a paused interaction domain with clean keyboard/modifier/grab state.
    pub fn resume_interaction_domain(
        &mut self,
        interaction_domain: InteractionDomainId,
    ) -> Result<(), InteractionDomainRuntimeError> {
        let seat_ids = self.interaction_domain_seat_ids(interaction_domain)?;
        for seat in &seat_ids {
            if let Some(runtime) = self.state.seat_runtime_mut(*seat)
                && runtime.capabilities.keyboard
                && runtime.keyboard.is_none()
            {
                runtime.keyboard =
                    Some(keyboard::Keyboard::new().map_err(|error| {
                        InteractionDomainRuntimeError::Keyboard(error.to_string())
                    })?);
            }
        }
        self.state
            .authority
            .resume_interaction_domain(interaction_domain)?;
        for seat in seat_ids {
            self.publish_seat_capabilities(seat);
        }
        self.state
            .queue_full_interaction_domain_damage(interaction_domain);
        Ok(())
    }

    /// Permanently revoke an agent interaction domain, remove its registry globals, quiesce
    /// every bound resource, and atomically return controlled groups to the
    /// fallback interaction domain in the core authority model.
    pub fn revoke_interaction_domain(
        &mut self,
        interaction_domain: InteractionDomainId,
        fallback: InteractionDomainId,
    ) -> Result<InteractionDomainRevocation, InteractionDomainRuntimeError> {
        let seat_ids = self.interaction_domain_seat_ids(interaction_domain)?;
        let fallback_seat = self
            .interaction_domain_seat_ids(fallback)?
            .into_iter()
            .next()
            .ok_or(InteractionDomainRuntimeError::InteractionDomainHasNoSeat(
                fallback,
            ))?;
        let groups = self.state.authority.snapshot().interaction_groups;
        let output_membership_before = groups
            .iter()
            .filter(|group| {
                group.control_interaction_domain == interaction_domain
                    || group
                        .observer_interaction_domains
                        .contains(&interaction_domain)
            })
            .map(|group| {
                (
                    group.id,
                    (
                        group.windows.iter().copied().collect::<Vec<_>>(),
                        std::iter::once(group.control_interaction_domain)
                            .chain(group.observer_interaction_domains.iter().copied())
                            .collect::<std::collections::BTreeSet<_>>(),
                    ),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let transfers = groups
            .into_iter()
            .filter(|group| group.control_interaction_domain == interaction_domain)
            .map(|group| (group.client, group.windows.into_iter().collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        let all_windows = transfers
            .iter()
            .flat_map(|(_, windows)| windows.iter().copied())
            .collect::<Vec<_>>();
        // Close every sandbox-only listener before changing authority so no
        // connection can enter while revocation is in progress.
        self.interaction_domain_portals
            .retain(|portal| portal.interaction_domain != interaction_domain);
        self.clear_transferred_focus(interaction_domain, &all_windows);
        let receipt = self
            .state
            .authority
            .revoke_interaction_domain(interaction_domain, fallback)?;
        self.state.domain_workspaces.remove(&interaction_domain);
        for (client, _) in &transfers {
            unsafe {
                self.state
                    .migrate_compatibility_resources(*client, fallback_seat);
            }
        }
        for (group, (windows, before)) in output_membership_before {
            let after = self.interaction_group_output_interaction_domains(group);
            unsafe {
                update_windows_output_membership(self.state.as_ref(), &windows, &before, &after);
            }
        }
        // Clients launched through this Interaction Domain's private portals are part of
        // the revoked sandbox, not transferable host applications. Disconnect
        // them synchronously so they cannot create new surfaces in the gap
        // before the process supervisor delivers SIGKILL.
        let launched_clients = self
            .state
            .clients
            .iter()
            .filter_map(|(raw, client)| {
                (self.state.client_initial_interaction_domains.get(client)
                    == Some(&interaction_domain))
                .then_some(*raw as *mut ffi::wl_client)
            })
            .collect::<Vec<_>>();
        for client in launched_clients {
            unsafe { ffi::wl_client_destroy(client) };
        }
        self.refresh_foreign_toplevel_visibility(&all_windows);
        for seat in seat_ids {
            self.quiesce_seat(seat);
            self.publish_seat_capabilities(seat);
            for global in &mut self.state.seat_globals {
                if global.seat == seat && global.active {
                    unsafe { ffi::wl_global_destroy(global.global) };
                    global.active = false;
                }
            }
        }
        for output in &mut self.state.output_globals {
            if output.interaction_domain == Some(interaction_domain) && output.active {
                unsafe { ffi::wl_global_destroy(output.global) };
                output.global = std::ptr::null_mut();
                output.active = false;
            }
        }
        let _ = self.layout_virtual_interaction_domain(interaction_domain);
        let _ = self.layout_virtual_interaction_domain(fallback);
        debug_assert!(self.state.authority.validate().is_ok());
        Ok(receipt)
    }

    /// Atomically move control of the target window's complete client
    /// interaction group to another interaction domain. tessera intentionally groups every
    /// toplevel on one Wayland client connection; a single-instance
    /// application therefore needs no app-side changes, while split authority
    /// can never create an ambiguous seat stream. Native multi-seat detection
    /// affects resource routing, not the transfer unit.
    pub fn transfer_window_control(
        &mut self,
        window: tessera_desktop::window::WindowId,
        target: InteractionDomainId,
        retain_source_as_observer: bool,
    ) -> Result<AuthorityTransfer, InteractionDomainRuntimeError> {
        let (group, client) = self
            .state
            .authority
            .interaction_group_for_window(window)
            .map(|group| (group.id, group.client))
            .ok_or(InteractionDomainError::UnknownWindow(window))?;
        let output_interaction_domains_before =
            self.interaction_group_output_interaction_domains(group);
        let target_seat = self
            .interaction_domain_seat_ids(target)?
            .into_iter()
            .next()
            .ok_or(InteractionDomainRuntimeError::InteractionDomainHasNoSeat(
                target,
            ))?;
        let receipt = self.state.authority.transfer_control(
            group,
            target,
            TransferOptions {
                retain_source_as_observer,
            },
        )?;
        let output_interaction_domains_after =
            self.interaction_group_output_interaction_domains(group);
        unsafe {
            update_windows_output_membership(
                self.state.as_ref(),
                &receipt.windows,
                &output_interaction_domains_before,
                &output_interaction_domains_after,
            );
        }
        self.clear_transferred_focus(receipt.from, &receipt.windows);
        unsafe {
            self.state
                .migrate_compatibility_resources(client, target_seat);
        }
        self.layout_virtual_interaction_domain(target)?;
        if receipt.from != HUMAN_INTERACTION_DOMAIN {
            self.layout_virtual_interaction_domain(receipt.from)?;
        }
        self.refresh_foreign_toplevel_visibility(&receipt.windows);
        debug_assert!(self.state.authority.validate().is_ok());
        Ok(receipt)
    }

    pub(crate) fn interaction_group_output_interaction_domains(
        &self,
        group: tessera_authority::interaction_domain::InteractionGroupId,
    ) -> std::collections::BTreeSet<InteractionDomainId> {
        self.state
            .authority
            .interaction_group(group)
            .map(|group| {
                std::iter::once(group.control_interaction_domain)
                    .chain(group.observer_interaction_domains.iter().copied())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Preview the exact interaction group that transferring `window` would move (ADR-0299).
    pub fn preview_interaction_group_transfer(
        &self,
        window: tessera_desktop::window::WindowId,
        target: InteractionDomainId,
        retain_source_as_observer: bool,
    ) -> Result<tessera_authority::interaction_domain::TransferPreview, InteractionDomainRuntimeError>
    {
        Ok(self
            .state
            .authority
            .preview_transfer(window, target, retain_source_as_observer)?)
    }

    /// Commit a bounded, optimistic Interaction Domain transaction and then apply its
    /// infallible protocol/runtime consequences. XKB objects needed by resume
    /// operations and target-seat existence are prepared before the authority
    /// model commits, so an error cannot leave model and protocol state split.
    pub fn transact_interaction_domains(
        &mut self,
        expected_revision: Option<u64>,
        mutations: &[InteractionDomainMutation],
    ) -> Result<InteractionDomainTransactionReceipt, InteractionDomainRuntimeError> {
        let mut prepared_keyboards = std::collections::BTreeMap::new();
        let mut output_membership_before = std::collections::BTreeMap::new();
        for mutation in mutations {
            match mutation {
                InteractionDomainMutation::TransferWindow { window, target, .. } => {
                    let window = *window;
                    let target = *target;
                    if self.interaction_domain_seat_ids(target)?.is_empty() {
                        return Err(InteractionDomainRuntimeError::InteractionDomainHasNoSeat(
                            target,
                        ));
                    }
                    if let Some(group) = self
                        .state
                        .authority
                        .interaction_group_for_window(window)
                        .map(|group| group.id)
                    {
                        output_membership_before.entry(group).or_insert_with(|| {
                            (
                                self.state
                                    .authority
                                    .interaction_group(group)
                                    .map(|group| group.windows.iter().copied().collect::<Vec<_>>())
                                    .unwrap_or_default(),
                                self.interaction_group_output_interaction_domains(group),
                            )
                        });
                    }
                }
                InteractionDomainMutation::SetObserver { group, .. } => {
                    let group = *group;
                    output_membership_before.entry(group).or_insert_with(|| {
                        (
                            self.state
                                .authority
                                .interaction_group(group)
                                .map(|group| group.windows.iter().copied().collect::<Vec<_>>())
                                .unwrap_or_default(),
                            self.interaction_group_output_interaction_domains(group),
                        )
                    });
                }
                InteractionDomainMutation::SetState {
                    interaction_domain,
                    state: tessera_authority::interaction_domain::InteractionDomainState::Active,
                } => {
                    for seat in self.interaction_domain_seat_ids(*interaction_domain)? {
                        let needs_keyboard = self.state.seat_runtime(seat).is_some_and(|runtime| {
                            runtime.capabilities.keyboard && runtime.keyboard.is_none()
                        });
                        if needs_keyboard && !prepared_keyboards.contains_key(&seat) {
                            prepared_keyboards.insert(
                                seat,
                                keyboard::Keyboard::new().map_err(|error| {
                                    InteractionDomainRuntimeError::Keyboard(error.to_string())
                                })?,
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        let receipt = self
            .state
            .authority
            .transact(expected_revision, mutations)?;

        for (mutation, result) in mutations.iter().zip(&receipt.results) {
            match result {
                InteractionDomainMutationResult::Transferred { receipt: transfer } => {
                    self.clear_transferred_focus(transfer.from, &transfer.windows);
                    if let Some((client, target_seat)) = self
                        .state
                        .authority
                        .interaction_group(transfer.group)
                        .and_then(|group| {
                            self.interaction_domain_seat_ids(transfer.to)
                                .ok()
                                .and_then(|seats| seats.into_iter().next())
                                .map(|seat| (group.client, seat))
                        })
                    {
                        unsafe {
                            self.state
                                .migrate_compatibility_resources(client, target_seat);
                        }
                    } else {
                        log::error!(
                            "[interaction_domain] missing target seat after committed transfer of group {:?} to {:?}",
                            transfer.group,
                            transfer.to
                        );
                        debug_assert!(false, "transaction preflight guaranteed a target seat");
                    }
                    let _ = self.layout_virtual_interaction_domain(transfer.to);
                    if transfer.from != HUMAN_INTERACTION_DOMAIN {
                        let _ = self.layout_virtual_interaction_domain(transfer.from);
                    }
                    self.refresh_foreign_toplevel_visibility(&transfer.windows);
                }
                InteractionDomainMutationResult::ObserverChanged {
                    group,
                    interaction_domain,
                    ..
                } => {
                    let _ = self.layout_virtual_interaction_domain(*interaction_domain);
                    let windows = self
                        .state
                        .authority
                        .interaction_group(*group)
                        .map(|group| group.windows.iter().copied().collect::<Vec<_>>())
                        .unwrap_or_default();
                    self.refresh_foreign_toplevel_visibility(&windows);
                }
                InteractionDomainMutationResult::OutputConfigured {
                    interaction_domain,
                    output,
                    ..
                } => {
                    unsafe {
                        update_interaction_domain_output_global(
                            self.state.as_mut(),
                            *interaction_domain,
                            *output,
                        );
                    }
                    let _ = self.layout_virtual_interaction_domain(*interaction_domain);
                }
                InteractionDomainMutationResult::StateChanged {
                    interaction_domain,
                    state,
                    ..
                } => {
                    let seats = match self.interaction_domain_seat_ids(*interaction_domain) {
                        Ok(seats) => seats,
                        Err(error) => {
                            log::error!(
                                "[interaction_domain] committed state mutation references unknown domain {:?}: {error}",
                                interaction_domain
                            );
                            debug_assert!(
                                false,
                                "committed state mutation references a known interaction_domain: {error}"
                            );
                            continue;
                        }
                    };
                    match state {
                        tessera_authority::interaction_domain::InteractionDomainState::Active => {
                            for seat in &seats {
                                if let Some(keyboard) = prepared_keyboards.remove(seat) {
                                    if let Some(runtime) = self.state.seat_runtime_mut(*seat) {
                                        runtime.keyboard = Some(keyboard);
                                    } else {
                                        log::error!(
                                            "[interaction_domain] authority seat {:?} missing runtime",
                                            seat
                                        );
                                        debug_assert!(false, "authority seat must have runtime");
                                    }
                                }
                            }
                            self.state
                                .queue_full_interaction_domain_damage(*interaction_domain);
                        }
                        tessera_authority::interaction_domain::InteractionDomainState::Paused => {
                            for seat in &seats {
                                self.quiesce_seat(*seat);
                            }
                        }
                        tessera_authority::interaction_domain::InteractionDomainState::Revoked => {
                            log::error!(
                                "[interaction_domain] unexpected transactional revocation for {:?}",
                                interaction_domain
                            );
                            debug_assert!(false, "revocation is not a transactional state");
                        }
                    }
                    for seat in seats {
                        self.publish_seat_capabilities(seat);
                    }
                }
            }
            debug_assert!(matches!(
                (mutation, result),
                (
                    InteractionDomainMutation::TransferWindow { .. },
                    InteractionDomainMutationResult::Transferred { .. }
                ) | (
                    InteractionDomainMutation::SetObserver { .. },
                    InteractionDomainMutationResult::ObserverChanged { .. },
                ) | (
                    InteractionDomainMutation::ConfigureOutput { .. },
                    InteractionDomainMutationResult::OutputConfigured { .. },
                ) | (
                    InteractionDomainMutation::SetState { .. },
                    InteractionDomainMutationResult::StateChanged { .. }
                )
            ));
        }
        for (group, (windows, before)) in output_membership_before {
            let after = self.interaction_group_output_interaction_domains(group);
            unsafe {
                update_windows_output_membership(self.state.as_ref(), &windows, &before, &after);
            }
        }
        debug_assert!(self.state.authority.validate().is_ok());
        Ok(receipt)
    }

    pub(crate) fn refresh_foreign_toplevel_visibility(
        &mut self,
        windows: &[tessera_desktop::window::WindowId],
    ) {
        for window in windows {
            let surface = self.find_surface_by_window_id(*window);
            if !surface.is_null() {
                unsafe {
                    extensions::foreign_toplevel_authority_changed(surface, self.state.as_mut())
                };
            }
        }
    }

    pub(crate) fn interaction_domain_seat_ids(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> Result<Vec<SeatId>, InteractionDomainError> {
        if self
            .state
            .authority
            .interaction_domain(interaction_domain)
            .is_none()
        {
            return Err(InteractionDomainError::UnknownInteractionDomain(
                interaction_domain,
            ));
        }
        Ok(self
            .state
            .authority
            .snapshot()
            .seats
            .into_iter()
            .filter(|seat| seat.interaction_domain == interaction_domain)
            .map(|seat| seat.id)
            .collect())
    }

    pub(crate) fn clear_transferred_focus(
        &mut self,
        source_interaction_domain: InteractionDomainId,
        windows: &[tessera_desktop::window::WindowId],
    ) {
        let seats = self
            .interaction_domain_seat_ids(source_interaction_domain)
            .unwrap_or_default();
        let time = self.epoch.elapsed().as_millis() as u32;
        for seat in seats {
            let (
                pointer,
                keyboard,
                implicit_surface,
                interactive_matches,
                has_drag,
                synthetic_matches,
            ) = self
                .state
                .seat_runtime(seat)
                .map(|runtime| {
                    (
                        runtime.pointer_focus,
                        runtime.keyboard_focus,
                        runtime.implicit_grab_surface,
                        runtime
                            .interactive
                            .is_some_and(|grab| windows.contains(&grab.window_id())),
                        runtime.drag.is_some(),
                        runtime
                            .synthetic_target
                            .is_some_and(|target| windows.contains(&target)),
                    )
                })
                .unwrap_or((
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    false,
                    false,
                    false,
                ));
            let pointer_moved = self.resource_belongs_to_windows(pointer, windows);
            let keyboard_moved = self.resource_belongs_to_windows(keyboard, windows);
            let implicit_moved = self.resource_belongs_to_windows(implicit_surface, windows);
            let drag_moved = has_drag
                && self
                    .state
                    .seat_runtime(seat)
                    .and_then(|runtime| runtime.drag.as_ref())
                    .is_some_and(|drag| {
                        self.resource_belongs_to_windows(drag.origin, windows)
                            || self.resource_belongs_to_windows(drag.focus, windows)
                    });
            if !pointer_moved
                && !keyboard_moved
                && !implicit_moved
                && !interactive_matches
                && !drag_moved
                && !synthetic_matches
            {
                continue;
            }
            let Some(_guard) = ActiveSeatGuard::enter(self.state.as_mut(), seat) else {
                continue;
            };

            // ADR-0299: Synthesize balanced button releases before leaving
            // pointer focus so no client is left with stranded pressed buttons.
            if pointer_moved || implicit_moved || synthetic_matches {
                let held_buttons: Vec<u32> =
                    self.state.client_pressed_buttons.iter().copied().collect();
                if !held_buttons.is_empty() && !self.state.pointer_focus.is_null() {
                    let focus_client =
                        unsafe { ffi::wl_resource_get_client(self.state.pointer_focus) };
                    for button in held_buttons {
                        let serial = unsafe { ffi::wl_display_next_serial(self.state.display) };
                        for p in self.iter_focus_pointers(focus_client) {
                            unsafe {
                                let ver = ffi::wl_resource_get_version(p);
                                ffi::wl_resource_post_event(
                                    p,
                                    ffi::WL_POINTER_BUTTON,
                                    serial,
                                    time,
                                    button,
                                    0u32,
                                );
                                if ver >= 5 {
                                    ffi::wl_resource_post_event(p, ffi::WL_POINTER_FRAME);
                                }
                            }
                        }
                    }
                }
                self.state.client_pressed_buttons.clear();
                self.state.implicit_grab_active = false;
                self.state.implicit_grab_surface = std::ptr::null_mut();
                if pointer_moved {
                    self.change_pointer_focus(std::ptr::null_mut());
                }
            }

            // ADR-0299: Synthesize balanced key releases and reset modifiers
            // on the outgoing seat before leaving keyboard focus (which also
            // tears down active text-input composition on this seat).
            if keyboard_moved || synthetic_matches {
                let held_keys: Vec<u32> = self.state.client_pressed_keys.keys().copied().collect();
                let mut mods_state = (0u32, 0u32, 0u32, 0u32);
                if let Some(kb) = self.state.keyboard.as_mut() {
                    for &code in &held_keys {
                        let outcome = kb.update_key(code, false);
                        mods_state = (
                            outcome.depressed,
                            outcome.latched,
                            outcome.locked,
                            outcome.group,
                        );
                    }
                }
                if (!held_keys.is_empty()
                    || self.state.depressed_mods != tessera_primitives::input::Mods::NONE)
                    && !self.state.keyboard_focus.is_null()
                {
                    let focus_client =
                        unsafe { ffi::wl_resource_get_client(self.state.keyboard_focus) };
                    for code in &held_keys {
                        let serial = unsafe { ffi::wl_display_next_serial(self.state.display) };
                        for k in self.iter_focus_keyboards(focus_client) {
                            unsafe {
                                ffi::wl_resource_post_event(
                                    k,
                                    ffi::WL_KEYBOARD_KEY,
                                    serial,
                                    time,
                                    *code,
                                    0u32,
                                );
                            }
                        }
                    }
                    let serial = unsafe { ffi::wl_display_next_serial(self.state.display) };
                    for k in self.iter_focus_keyboards(focus_client) {
                        unsafe {
                            ffi::wl_resource_post_event(
                                k,
                                ffi::WL_KEYBOARD_MODIFIERS,
                                serial,
                                mods_state.0,
                                mods_state.1,
                                mods_state.2,
                                mods_state.3,
                            );
                        }
                    }
                }
                self.state.client_pressed_keys.clear();
                self.state.depressed_mods = tessera_primitives::input::Mods(mods_state.0);
                if keyboard_moved {
                    self.change_keyboard_focus(std::ptr::null_mut());
                }
            }

            if interactive_matches {
                self.finish_interactive();
            }
            if drag_moved {
                unsafe { cancel_drag(self.state.as_mut(), true) };
            }
            if synthetic_matches {
                self.state.synthetic_target = None;
            }
        }
    }

    pub(crate) fn resource_belongs_to_windows(
        &self,
        resource: *mut ffi::wl_resource,
        windows: &[tessera_desktop::window::WindowId],
    ) -> bool {
        if resource.is_null() {
            return false;
        }
        let rec = unsafe { ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec };
        let root = unsafe { surface_root_toplevel(rec) };
        !root.is_null() && windows.contains(unsafe { &(*root).window.id })
    }

    pub(crate) fn layout_virtual_interaction_domain(
        &mut self,
        interaction_domain: InteractionDomainId,
    ) -> Result<(), InteractionDomainRuntimeError> {
        let Some(output) = self.interaction_domain_output(interaction_domain) else {
            if self
                .state
                .authority
                .interaction_domain(interaction_domain)
                .is_some()
            {
                return Ok(());
            }
            return Err(
                InteractionDomainError::UnknownInteractionDomain(interaction_domain).into(),
            );
        };
        let mut windows = self
            .state
            .authority
            .snapshot()
            .interaction_groups
            .into_iter()
            .filter(|group| {
                group.control_interaction_domain == interaction_domain
                    || group
                        .observer_interaction_domains
                        .contains(&interaction_domain)
            })
            .flat_map(|group| group.windows)
            .collect::<Vec<_>>();
        windows.sort_unstable();
        windows.dedup();
        self.state.interaction_domain_placements.retain(
            |(placement_interaction_domain, window), _| {
                *placement_interaction_domain != interaction_domain || windows.contains(window)
            },
        );
        let area = tessera_primitives::Rect::new(0, 0, output.width as i32, output.height as i32);
        let slots = tessera_desktop::layout::grid::grid_with_spacing(area, windows.len(), 48, 24);
        for (window, slot) in windows.into_iter().zip(slots) {
            let rec = self.find_surface_by_window_id(window);
            let size = if rec.is_null() {
                slot.size
            } else {
                unsafe {
                    if (*rec).window.size.w > 0 && (*rec).window.size.h > 0 {
                        (*rec).window.size
                    } else {
                        surface_logical_size(&*rec)
                    }
                }
            };
            self.state.interaction_domain_placements.insert(
                (interaction_domain, window),
                tessera_desktop::layout::grid::fit(slot, size),
            );
        }
        // Placements may have shifted for every window, so a full-output
        // invalidation is the only conservative damage until the new layout is
        // presented. Surface commits use window-local damage thereafter.
        self.state
            .queue_full_interaction_domain_damage(interaction_domain);
        Ok(())
    }

    pub(crate) fn publish_seat_capabilities(&mut self, seat: SeatId) {
        let capabilities = seat_wire_capabilities(&self.state, seat);
        let resources = self
            .state
            .seat_runtime(seat)
            .map(|runtime| runtime.seat_resources.clone())
            .unwrap_or_default();
        for resource in resources.into_iter().filter(|resource| !resource.is_null()) {
            unsafe {
                ffi::wl_resource_post_event(resource, ffi::WL_SEAT_CAPABILITIES, capabilities)
            };
        }
    }

    pub(crate) fn quiesce_seat(&mut self, seat: SeatId) {
        let Some(_guard) = ActiveSeatGuard::enter_existing(self.state.as_mut(), seat) else {
            return;
        };
        self.change_pointer_focus(std::ptr::null_mut());
        self.change_keyboard_focus(std::ptr::null_mut());
        let Some(runtime) = self.state.seat_runtime_mut(seat) else {
            return;
        };
        unsafe {
            for touch in runtime
                .touch_resources
                .iter()
                .copied()
                .filter(|resource| !resource.is_null())
            {
                ffi::wl_resource_post_event(touch, ffi::WL_TOUCH_CANCEL);
            }
        }
        runtime.pointer_focus = std::ptr::null_mut();
        runtime.keyboard_focus = std::ptr::null_mut();
        runtime.tablet_focus = std::ptr::null_mut();
        runtime.implicit_grab_active = false;
        runtime.implicit_grab_surface = std::ptr::null_mut();
        runtime.client_pressed_buttons.clear();
        runtime.interactive = None;
        runtime.compositor_pointer_grab = false;
        runtime.drag = None;
        runtime.swipe_gesture_client = std::ptr::null_mut();
        runtime.pinch_gesture_client = std::ptr::null_mut();
        runtime.hold_gesture_client = std::ptr::null_mut();
        runtime.depressed_mods = tessera_primitives::input::Mods::NONE;
        runtime.client_pressed_keys.clear();
        runtime.keyboard = None;
        runtime.cursor_surface = std::ptr::null_mut();
        runtime.cursor_hidden = false;
        runtime.cursor_shape = 1;
        // Clipboard managers bound to this seat must hear `finished` and
        // release their devices; the seat's selection slot is going away.
        unsafe {
            crate::protocol::finish_data_control_devices(self.state.as_mut(), seat);
        }
    }

    /// Non-blockingly poll all staged dma-buf commits whose explicit acquire
    /// fences were unsignaled at commit time, promoting any that have signaled
    /// (or reached the bounded hold-back deadline) into the live scene
    /// (ADR-0302 `[INV-ARCH-103]`).
    pub fn promote_ready_dmabuf_commits(&mut self) -> usize {
        let now_ns = crate::monotonic_ns();
        let mut promoted = 0usize;
        for &rec in &self.state.surfaces {
            if unsafe { crate::protocol::promote_staged_dmabuf(rec, now_ns) } {
                promoted += 1;
            }
        }
        promoted
    }

    /// Next wake duration needed for staged dma-buf commits (ADR-0302 `[INV-ARCH-103]`).
    ///
    /// - When a staged commit already has a Wayland epoll watch on its `sync_file`
    ///   fd, the kernel wakes the loop in microseconds with **zero polling**; we
    ///   only return the remaining hold-back deadline (<= 250 ms) as a safety net.
    /// - When a staged commit holds an unmaterialized future `wp_linux_drm_syncobj_v1`
    ///   point with no `sync_file` yet, return a brief 2 ms probe interval until it
    ///   materializes and attaches to epoll.
    pub fn next_staged_dmabuf_wake_in(&self) -> Option<std::time::Duration> {
        let now_ns = crate::monotonic_ns();
        let mut best_ns: Option<u64> = None;
        for &rec in &self.state.surfaces {
            if rec.is_null() {
                continue;
            }
            let Some(staged) = (unsafe { (*rec).staged_dmabuf.as_ref() }) else {
                continue;
            };
            let wait_ns = if staged.fence_event_source.is_null() {
                // Unmaterialized future syncobj point: short probe until epoll attaches.
                2_000_000
            } else if unsafe { !(*rec).shell_panel.is_null() } {
                // Panel promotion waits for the fence event even after a long stall.
                continue;
            } else {
                // Epoll-watched sync_file: zero polling, only wake at the bounded deadline.
                let elapsed = now_ns.saturating_sub(staged.staged_at_ns);
                crate::STAGED_DMABUF_HOLD_DEADLINE_NS.saturating_sub(elapsed)
            };
            best_ns = Some(best_ns.map_or(wait_ns, |cur| cur.min(wait_ns)));
        }
        best_ns.map(std::time::Duration::from_nanos)
    }

    /// Process pending client events and flush queued events. Non-blocking.
    pub fn dispatch(&mut self) {
        self.accept_interaction_domain_portal_clients();
        unsafe {
            let loop_ = ffi::wl_display_get_event_loop(self.state.display);
            ffi::wl_event_loop_dispatch(loop_, 0);
        }
        // One `xdg_toplevel.configure` per dispatch pass for an in-flight
        // interactive resize. Pointer motion inside one pass can arrive many
        // times; only the final size of the pass can be composited, so posting
        // an intermediate configure buys the client extra buffer rebuilds for
        // frames nobody sees. The model keeps every size; the wire message is
        // the pass's last one.
        self.flush_pending_size_configures();
        self.promote_ready_dmabuf_commits();
        self.reap_retired_buffers();
        unsafe {
            ffi::wl_display_flush_clients(self.state.display);
        }
        let pending_layouts = std::mem::take(&mut self.state.pending_interaction_domain_layouts);
        for interaction_domain in pending_layouts {
            if let Err(error) = self.layout_virtual_interaction_domain(interaction_domain) {
                log::warn!(
                    "could not update InteractionDomain {} layout: {error}",
                    interaction_domain.0
                );
            }
        }
        if let Some((seat, surface)) = self.state.pending_activation.take()
            && let Some(_guard) = ActiveSeatGuard::enter(self.state.as_mut(), seat)
        {
            self.change_keyboard_focus(surface);
        }
        // A toplevel that maps without taking focus (hidden workspace,
        // observation mirror, minimized) lands at the Vec tail from its
        // wl_surface creation; keep it below the always-on-top band.
        self.restack_always_on_top_band();
        let pending_keyboard_focus = std::mem::take(&mut self.state.pending_keyboard_focus);
        for (seat, pending) in pending_keyboard_focus {
            if let Some(_guard) = ActiveSeatGuard::enter(self.state.as_mut(), seat) {
                // `pending_activation` was applied above, so a restoration
                // that loses to a newer window is dropped here instead of
                // stealing focus back.
                if unsafe {
                    deferred_focus_restoration_applies(
                        self.state.as_ref(),
                        self.state.keyboard_focus,
                        pending.restoring_from,
                        pending.target,
                    )
                } {
                    self.change_keyboard_focus(pending.target);
                }
            }
        }
        if self.state.lock_focus_dirty {
            self.state.lock_focus_dirty = false;
            let focus = self.state.pending_lock_focus;
            self.change_pointer_focus(focus);
            self.change_keyboard_focus(focus);
        }
        // Scene-driven pointer re-hits (surface map/unmap under a stationary
        // cursor, popup dismissal). Runs after the keyboard restorations so a
        // focus-pinning grab is already in place, and before the session-lock
        // focus owner so the lock's explicit target always wins.
        let pending_pointer_rehit = std::mem::take(&mut self.state.pending_pointer_rehit);
        for seat in pending_pointer_rehit {
            if let Some(_guard) = ActiveSeatGuard::enter(self.state.as_mut(), seat) {
                self.rehit_pointer_after_stack_change();
            }
        }
        if self.state.session_lock_phase.is_active() {
            // The compositor-rendered opaque fallback is sufficient after the
            // bounded grace period even if the locker has not mapped every
            // output yet. The event is deferred until presentation_complete.
            self.state
                .session_lock_phase
                .expire_surface_grace(std::time::Instant::now(), std::time::Duration::from_secs(1));
        }
        unsafe {
            extensions::update_idle_notifications(self.state.as_mut());
            ffi::wl_display_flush_clients(self.state.display);
        }
    }

    /// Drain scene damage in virtual-output logical coordinates.
    ///
    /// A surface commit invalidates the complete Interaction Domain-local placement of its
    /// root toplevel. This is deliberately conservative: transform, viewport,
    /// subsurface and layout changes cannot under-report pixels, while agents
    /// can still avoid polling or recapturing unrelated outputs. Topology
    /// changes enqueue full-output damage. The queue is bounded to at most 64
    /// rectangles per Interaction Domain, collapsing excess entries to one bounding box.
    pub fn take_interaction_domain_damage(
        &mut self,
    ) -> std::collections::BTreeMap<InteractionDomainId, Vec<tessera_primitives::Rect>> {
        let changed_windows = std::mem::take(&mut self.state.damaged_windows);
        let mut damage = std::mem::take(&mut self.state.pending_interaction_domain_damage);

        if self.state.session_lock_phase.is_active() {
            return std::collections::BTreeMap::new();
        }

        for window in changed_windows {
            for ((interaction_domain, placement_window), placement) in
                &self.state.interaction_domain_placements
            {
                if *placement_window != window
                    || !self
                        .state
                        .authority
                        .interaction_domain_observes_window(*interaction_domain, window)
                {
                    continue;
                }
                let Some(record) = self.state.authority.interaction_domain(*interaction_domain)
                else {
                    continue;
                };
                if record.state
                    != tessera_authority::interaction_domain::InteractionDomainState::Active
                    || !matches!(record.presentation, PresentationTarget::Virtual { .. })
                {
                    continue;
                }
                damage
                    .entry(*interaction_domain)
                    .or_default()
                    .push(*placement);
            }
        }

        damage.retain(|interaction_domain, rects| {
            let Some(record) = self.state.authority.interaction_domain(*interaction_domain) else {
                return false;
            };
            let PresentationTarget::Virtual { output } = record.presentation else {
                return false;
            };
            if record.state != tessera_authority::interaction_domain::InteractionDomainState::Active
            {
                return false;
            }
            normalize_interaction_domain_damage(
                rects,
                tessera_primitives::Rect::new(0, 0, output.width as i32, output.height as i32),
            );
            !rects.is_empty()
        });
        damage
    }

    /// Set or clear the effective surfaceless idle inhibitor held by scoped
    /// IPC connections. While set and honored, idle notifications stay resumed
    /// as if a visible per-surface inhibitor were active.
    pub fn set_ipc_idle_inhibit(&mut self, inhibited: bool) {
        unsafe { extensions::set_ipc_idle_inhibit(self.state.as_mut(), inhibited) };
    }
    /// Effective aggregate after surface visibility and lock filtering.
    pub fn idle_inhibited(&self) -> bool {
        self.state.idle_inhibited
    }

    /// Whether normal client content and compositor chrome must be hidden.
    /// This becomes true as soon as a lock request is accepted, before the
    /// protocol's `locked` event, so the next frame fails closed.
    pub fn session_locked(&self) -> bool {
        self.state.session_lock_phase.is_active()
    }

    /// Whether a secure frame has been physically presented and acknowledged.
    /// Power transitions must not rely on the earlier request-time state.
    pub fn session_lock_confirmed(&self) -> bool {
        self.state.session_lock_phase.is_confirmed()
    }

    /// A newly blanked/locked frame must be confirmed on every output before
    /// the protocol lock request can be acknowledged.
    pub fn lock_confirmation_pending(&self) -> bool {
        self.state.session_lock_phase.frame_pending()
    }

    pub fn pending_lock_epoch(&self) -> Option<u64> {
        self.lock_confirmation_pending()
            .then_some(self.state.session_lock_epoch)
    }

    /// Confirm that the just-submitted secure frame reached all outputs.
    pub fn presentation_complete(&mut self) {
        unsafe { extensions::session_lock_presented(self.state.as_mut()) };
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
    }
}
