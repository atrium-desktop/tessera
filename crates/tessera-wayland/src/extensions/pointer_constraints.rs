use super::*;

// ----- pointer-constraints-unstable-v1 ------------------------------------

struct PointerConstraintRec {
    state: *mut State,
    surface: *mut ffi::wl_resource,
    pointer: *mut ffi::wl_resource,
    locked: bool,
    lifetime: u32,
    active: bool,
    consumed: bool,
    region: Option<Vec<tessera_primitives::Rect>>,
    cursor_hint: Option<(f32, f32)>,
}

impl PointerConstraintRec {
    /// Whether this constraint currently governs the pointer focused on
    /// `focus`: only an active constraint on the focused surface applies.
    fn governs(&self, focus: *mut ffi::wl_resource) -> bool {
        self.active && self.surface == focus
    }
}

static POINTER_CONSTRAINTS_IMPL: ffi::zwp_pointer_constraints_v1_interface_impl =
    ffi::zwp_pointer_constraints_v1_interface_impl {
        destroy: crate::res_destroy,
        lock_pointer: pc_lock_pointer,
        confine_pointer: pc_confine_pointer,
    };

static CONFINED_POINTER_IMPL: ffi::zwp_confined_pointer_v1_interface_impl =
    ffi::zwp_confined_pointer_v1_interface_impl {
        destroy: pointer_constraint_destroy,
        set_region: pointer_constraint_set_region,
    };

static LOCKED_POINTER_IMPL: ffi::zwp_locked_pointer_v1_interface_impl =
    ffi::zwp_locked_pointer_v1_interface_impl {
        destroy: pointer_constraint_destroy,
        set_cursor_position_hint: locked_pointer_set_cursor_hint,
        set_region: pointer_constraint_set_region,
    };

pub(crate) unsafe extern "C" fn pointer_constraints_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_bound_resource_create(
            client,
            &ffi::zwp_pointer_constraints_v1_interface,
            version,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &POINTER_CONSTRAINTS_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn pc_lock_pointer(
    client: *mut ffi::wl_client,
    pc: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
    pointer: *mut ffi::wl_resource,
    region: *mut ffi::wl_resource,
    lifetime: u32,
) {
    unsafe {
        create_pointer_constraint(client, pc, id, surface, pointer, region, lifetime, true);
    }
}

unsafe extern "C" fn pc_confine_pointer(
    client: *mut ffi::wl_client,
    pc: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
    pointer: *mut ffi::wl_resource,
    region: *mut ffi::wl_resource,
    lifetime: u32,
) {
    unsafe {
        create_pointer_constraint(client, pc, id, surface, pointer, region, lifetime, false);
    }
}

unsafe fn create_pointer_constraint(
    client: *mut ffi::wl_client,
    manager: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
    pointer: *mut ffi::wl_resource,
    region: *mut ffi::wl_resource,
    lifetime: u32,
    locked: bool,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(manager) as *mut State;
        let origin = (*state).seat_origin_for_resource(pointer);
        let Some(_guard) = crate::ActiveSeatGuard::for_resource(state, pointer, true) else {
            return;
        };
        let seat = (*state).active_seat;
        if lifetime != 1 && lifetime != 2 {
            return;
        }
        let duplicate = (*state)
            .pointer_constraints
            .iter()
            .copied()
            .any(|resource| {
                if resource.is_null() {
                    return false;
                }
                let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
                !rec.is_null() && (*rec).surface == surface && (*rec).pointer == pointer
            });
        if duplicate {
            ffi::wl_resource_post_error(
                manager,
                1,
                c"pointer is already constrained on this surface".as_ptr(),
            );
            return;
        }
        let interface = if locked {
            &ffi::zwp_locked_pointer_v1_interface
        } else {
            &ffi::zwp_confined_pointer_v1_interface
        };
        let res = ffi::checked_child_resource_create(client, manager, interface, id);
        if res.is_null() {
            return;
        }
        let region = copy_region(region);
        let active = (*state).pointer_focus == surface;
        let rec = Box::into_raw(Box::new(PointerConstraintRec {
            state,
            surface,
            pointer,
            locked,
            lifetime,
            active,
            consumed: false,
            region,
            cursor_hint: None,
        }));
        let implementation = if locked {
            &LOCKED_POINTER_IMPL as *const _ as *const c_void
        } else {
            &CONFINED_POINTER_IMPL as *const _ as *const c_void
        };
        ffi::wl_resource_set_implementation(
            res,
            implementation,
            rec as *mut c_void,
            Some(pointer_constraint_resource_destroy),
        );
        (*state).track_routed_seat_resource(res, origin.unwrap_or(seat), seat);
        (*state).pointer_constraints.push(res);
        if active {
            ffi::wl_resource_post_event(
                res,
                if locked {
                    ffi::ZWP_LOCKED_POINTER_V1_LOCKED
                } else {
                    ffi::ZWP_CONFINED_POINTER_V1_CONFINED
                },
            );
        }
    }
}

unsafe fn copy_region(region: *mut ffi::wl_resource) -> Option<Vec<tessera_primitives::Rect>> {
    unsafe {
        if region.is_null() {
            return None;
        }
        let region = ffi::wl_resource_get_user_data(region) as *mut crate::RegionRec;
        if region.is_null() {
            Some(Vec::new())
        } else {
            Some((*region).rects.clone())
        }
    }
}

unsafe extern "C" fn pointer_constraint_set_region(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    region: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
        if !rec.is_null() {
            (*rec).region = copy_region(region);
        }
    }
}

unsafe extern "C" fn locked_pointer_set_cursor_hint(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
        if !rec.is_null() && (*rec).locked {
            (*rec).cursor_hint = Some((x as f32 / 256.0, y as f32 / 256.0));
        }
    }
}

unsafe extern "C" fn pointer_constraint_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn pointer_constraint_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
        if rec.is_null() {
            return;
        }
        if let Some(_guard) = crate::ActiveSeatGuard::for_resource((*rec).state, resource, false) {
            (*(*rec).state)
                .pointer_constraints
                .retain(|r| *r != resource);
            (*(*rec).state).untrack_seat_resource(resource);
        }
        drop(Box::from_raw(rec));
    }
}

pub(crate) unsafe fn pointer_constraint_focus_changed(
    state: *mut State,
    old_focus: *mut ffi::wl_resource,
    new_focus: *mut ffi::wl_resource,
) {
    unsafe {
        if state.is_null() {
            return;
        }
        for resource in (*state).pointer_constraints.clone() {
            if resource.is_null() {
                continue;
            }
            let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
            if rec.is_null() {
                continue;
            }
            if (*rec).active && (*rec).surface == old_focus {
                (*rec).active = false;
                ffi::wl_resource_post_event(
                    resource,
                    if (*rec).locked {
                        ffi::ZWP_LOCKED_POINTER_V1_UNLOCKED
                    } else {
                        ffi::ZWP_CONFINED_POINTER_V1_UNCONFINED
                    },
                );
                if (*rec).locked
                    && let Some((x, y)) = (*rec).cursor_hint
                {
                    let surface = ffi::wl_resource_get_user_data(old_focus) as *mut SurfaceRec;
                    if !surface.is_null() {
                        // The hint is surface-local; restore it relative to
                        // the buffer's draw origin (window-geometry insets).
                        let origin = crate::surface_draw_origin(&*surface);
                        (*state).pointer_x = origin.x as f32 + x;
                        (*state).pointer_y = origin.y as f32 + y;
                    }
                }
                if (*rec).lifetime == 1 {
                    (*rec).consumed = true;
                }
            }
            if !(*rec).active && !(*rec).consumed && (*rec).surface == new_focus {
                (*rec).active = true;
                ffi::wl_resource_post_event(
                    resource,
                    if (*rec).locked {
                        ffi::ZWP_LOCKED_POINTER_V1_LOCKED
                    } else {
                        ffi::ZWP_CONFINED_POINTER_V1_CONFINED
                    },
                );
            }
        }
    }
}

/// A lock or confine can redirect a validated point after the first motion.
/// Check both the existing focus and any constraint the hit would activate.
pub(crate) fn desktop_pointer_constrained(state: &State, hit: *mut ffi::wl_resource) -> bool {
    state.pointer_constraints.iter().copied().any(|resource| {
        if resource.is_null() {
            return false;
        }
        // SAFETY: only live constraint resources are registered on this display thread.
        unsafe {
            let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
            !rec.is_null()
                && ((*rec).governs(state.pointer_focus)
                    || ((*rec).surface == hit && !(*rec).consumed))
        }
    })
}

pub(crate) unsafe fn constrain_pointer_motion(state: *mut State, x: f32, y: f32) -> (f32, f32) {
    unsafe {
        if state.is_null() || (*state).pointer_focus.is_null() {
            return (x, y);
        }
        for resource in (*state).pointer_constraints.clone() {
            if resource.is_null() {
                continue;
            }
            let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
            if rec.is_null() || !(*rec).governs((*state).pointer_focus) {
                continue;
            }
            if (*rec).locked {
                return ((*state).pointer_x, (*state).pointer_y);
            }
            let surface = ffi::wl_resource_get_user_data((*rec).surface) as *mut SurfaceRec;
            if surface.is_null() {
                return (x, y);
            }
            let local_x = x - crate::surface_draw_origin(&*surface).x as f32;
            let local_y = y - crate::surface_draw_origin(&*surface).y as f32;
            let bounds = (*rec).region.clone().unwrap_or_else(|| {
                let size = crate::surface_logical_size(&*surface);
                vec![tessera_primitives::Rect::new(0, 0, size.w, size.h)]
            });
            if bounds.is_empty() {
                return ((*state).pointer_x, (*state).pointer_y);
            }
            if bounds.iter().any(|rect| {
                rect.contains(tessera_primitives::Point {
                    x: local_x.floor() as i32,
                    y: local_y.floor() as i32,
                })
            }) {
                return (x, y);
            }
            let Some((cx, cy, _)) = bounds
                .iter()
                .map(|rect| {
                    let min_x = rect.origin.x as f32;
                    let min_y = rect.origin.y as f32;
                    let max_x = (rect.origin.x + rect.size.w).saturating_sub(1) as f32;
                    let max_y = (rect.origin.y + rect.size.h).saturating_sub(1) as f32;
                    let cx = local_x.clamp(min_x, max_x.max(min_x));
                    let cy = local_y.clamp(min_y, max_y.max(min_y));
                    let distance = (local_x - cx).powi(2) + (local_y - cy).powi(2);
                    (cx, cy, distance)
                })
                .min_by(|a, b| a.2.total_cmp(&b.2))
            else {
                return (x, y);
            };
            let origin = crate::surface_draw_origin(&*surface);
            return (origin.x as f32 + cx, origin.y as f32 + cy);
        }
        (x, y)
    }
}

/// Whether an active lock constraint currently holds the pointer. While true,
/// the pointer's absolute position is frozen, so `wl_pointer.motion` must not
/// be sent — only `zwp_relative_pointer_v1` relative motion reaches the
/// client. A confine constraint never locks: confined pointers keep receiving
/// absolute motion within their region.
pub(crate) unsafe fn pointer_lock_active(state: *mut State) -> bool {
    unsafe {
        if state.is_null() || (*state).pointer_focus.is_null() {
            return false;
        }
        let focus = (*state).pointer_focus;
        for resource in (*state).pointer_constraints.clone() {
            if resource.is_null() {
                continue;
            }
            let rec = ffi::wl_resource_get_user_data(resource) as *mut PointerConstraintRec;
            if rec.is_null() {
                continue;
            }
            if (*rec).governs(focus) {
                return (*rec).locked;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constraint(
        active: bool,
        locked: bool,
        surface: *mut ffi::wl_resource,
    ) -> PointerConstraintRec {
        PointerConstraintRec {
            state: std::ptr::null_mut(),
            surface,
            pointer: std::ptr::null_mut(),
            locked,
            lifetime: 1,
            active,
            consumed: false,
            region: None,
            cursor_hint: None,
        }
    }

    #[test]
    fn only_an_active_constraint_on_the_focused_surface_governs_the_pointer() {
        let surface = 0x100usize as *mut ffi::wl_resource;
        let other = 0x200usize as *mut ffi::wl_resource;
        assert!(constraint(true, true, surface).governs(surface));
        assert!(
            !constraint(false, true, surface).governs(surface),
            "an unfocused (inactive) lock must not hold the pointer"
        );
        assert!(!constraint(true, true, other).governs(surface));
    }

    #[test]
    fn a_confine_governs_but_never_locks() {
        let surface = 0x100usize as *mut ffi::wl_resource;
        let confine = constraint(true, false, surface);
        // Confined pointers keep receiving wl_pointer.motion within the
        // region; only a lock suppresses absolute motion.
        assert!(confine.governs(surface));
        assert!(!confine.locked);
        let lock = constraint(true, true, surface);
        assert!(lock.governs(surface) && lock.locked);
    }
}
