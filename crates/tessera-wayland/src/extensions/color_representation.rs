use super::*;
use tessera_primitives::color::{
    AlphaMode, ChromaLocation, ColorRange, ColorRepresentation, YuvCoefficients,
};

// ----- color-representation-v1 --------------------------------------------

const COLOR_REPR_MANAGER_ERROR_SURFACE_EXISTS: u32 = 1;
const COLOR_REPR_SURFACE_ERROR_ALPHA_MODE: u32 = 1;
const COLOR_REPR_SURFACE_ERROR_COEFFICIENTS: u32 = 2;
const COLOR_REPR_SURFACE_ERROR_INERT: u32 = 4;
const COLOR_REPR_SURFACE_ERROR_CHROMA_LOCATION: u32 = 5;

const ALPHA_MODE_PREMULTIPLIED_ELECTRICAL: u32 = 0;
const ALPHA_MODE_STRAIGHT: u32 = 2;

const COEFF_IDENTITY: u32 = 1;
const COEFF_BT709: u32 = 2;
const COEFF_BT601: u32 = 4;
const COEFF_BT2020: u32 = 6;

const RANGE_FULL: u32 = 1;
const RANGE_LIMITED: u32 = 2;

const SUPPORTED_COEFFS_AND_RANGES: &[(u32, u32)] = &[
    (COEFF_IDENTITY, RANGE_FULL),
    (COEFF_BT709, RANGE_LIMITED),
    (COEFF_BT709, RANGE_FULL),
    (COEFF_BT601, RANGE_LIMITED),
    (COEFF_BT601, RANGE_FULL),
    (COEFF_BT2020, RANGE_LIMITED),
    (COEFF_BT2020, RANGE_FULL),
];

fn decode_alpha_mode(wire: u32) -> Option<AlphaMode> {
    match wire {
        ALPHA_MODE_PREMULTIPLIED_ELECTRICAL => Some(AlphaMode::PremultipliedElectrical),
        ALPHA_MODE_STRAIGHT => Some(AlphaMode::Straight),
        _ => None,
    }
}

fn decode_coefficients_and_range(coeff: u32, range: u32) -> Option<(YuvCoefficients, ColorRange)> {
    if !SUPPORTED_COEFFS_AND_RANGES.contains(&(coeff, range)) {
        return None;
    }
    let c = match coeff {
        COEFF_IDENTITY => YuvCoefficients::Identity,
        COEFF_BT709 => YuvCoefficients::Bt709,
        COEFF_BT601 => YuvCoefficients::Bt601,
        COEFF_BT2020 => YuvCoefficients::Bt2020,
        _ => return None,
    };
    let r = match range {
        RANGE_FULL => ColorRange::Full,
        RANGE_LIMITED => ColorRange::Limited,
        _ => return None,
    };
    Some((c, r))
}

fn decode_chroma_location(wire: u32) -> Option<ChromaLocation> {
    match wire {
        1 => Some(ChromaLocation::Type0),
        2 => Some(ChromaLocation::Type1),
        3 => Some(ChromaLocation::Type2),
        4 => Some(ChromaLocation::Type3),
        5 => Some(ChromaLocation::Type4),
        6 => Some(ChromaLocation::Type5),
        _ => None,
    }
}

struct ColorReprSurfaceRec {
    surface: *mut SurfaceRec,
}

static COLOR_REPR_MANAGER_IMPL: ffi::wp_color_representation_manager_v1_interface_impl =
    ffi::wp_color_representation_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        get_surface: color_repr_get_surface,
    };

static COLOR_REPR_SURFACE_IMPL: ffi::wp_color_representation_surface_v1_interface_impl =
    ffi::wp_color_representation_surface_v1_interface_impl {
        destroy: color_repr_surface_destroy,
        set_alpha_mode: color_repr_set_alpha_mode,
        set_coefficients_and_range: color_repr_set_coefficients_and_range,
        set_chroma_location: color_repr_set_chroma_location,
    };

pub(crate) unsafe extern "C" fn color_representation_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_bound_resource_create(
            client,
            &ffi::wp_color_representation_manager_v1_interface,
            version,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &COLOR_REPR_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
        for mode in [ALPHA_MODE_PREMULTIPLIED_ELECTRICAL, ALPHA_MODE_STRAIGHT] {
            ffi::wl_resource_post_event(
                res,
                ffi::WP_COLOR_REPRESENTATION_MANAGER_V1_SUPPORTED_ALPHA_MODE,
                mode,
            );
        }
        for &(coeff, range) in SUPPORTED_COEFFS_AND_RANGES {
            ffi::wl_resource_post_event(
                res,
                ffi::WP_COLOR_REPRESENTATION_MANAGER_V1_SUPPORTED_COEFFICIENTS_AND_RANGES,
                coeff,
                range,
            );
        }
        ffi::wl_resource_post_event(res, ffi::WP_COLOR_REPRESENTATION_MANAGER_V1_DONE);
    }
}

unsafe extern "C" fn color_repr_get_surface(
    client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).color_representation_res.is_null() {
            ffi::wl_resource_post_error(
                mgr,
                COLOR_REPR_MANAGER_ERROR_SURFACE_EXISTS,
                c"wl_surface already has a wp_color_representation_surface_v1".as_ptr(),
            );
            return;
        }
        let res = ffi::checked_child_resource_create(
            client,
            mgr,
            &ffi::wp_color_representation_surface_v1_interface,
            id,
        );
        if res.is_null() {
            return;
        }
        let surf_rec = Box::into_raw(Box::new(ColorReprSurfaceRec { surface: rec }));
        ffi::wl_resource_set_implementation(
            res,
            &COLOR_REPR_SURFACE_IMPL as *const _ as *const c_void,
            surf_rec as *mut c_void,
            Some(color_repr_surface_resource_destroy),
        );
        (*rec).color_representation_res = res;
    }
}

unsafe extern "C" fn color_repr_set_alpha_mode(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    alpha_mode: u32,
) {
    unsafe {
        let surf_rec = ffi::wl_resource_get_user_data(resource) as *mut ColorReprSurfaceRec;
        if surf_rec.is_null() || (*surf_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                COLOR_REPR_SURFACE_ERROR_INERT,
                c"wp_color_representation_surface_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        let Some(mode) = decode_alpha_mode(alpha_mode) else {
            ffi::wl_resource_post_error(
                resource,
                COLOR_REPR_SURFACE_ERROR_ALPHA_MODE,
                c"wp_color_representation_surface_v1: unsupported alpha_mode".as_ptr(),
            );
            return;
        };
        (*(*surf_rec).surface)
            .pending_color_representation
            .alpha_mode = mode;
    }
}

unsafe extern "C" fn color_repr_set_coefficients_and_range(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    coefficients: u32,
    range: u32,
) {
    unsafe {
        let surf_rec = ffi::wl_resource_get_user_data(resource) as *mut ColorReprSurfaceRec;
        if surf_rec.is_null() || (*surf_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                COLOR_REPR_SURFACE_ERROR_INERT,
                c"wp_color_representation_surface_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        let Some(decoded) = decode_coefficients_and_range(coefficients, range) else {
            ffi::wl_resource_post_error(
                resource,
                COLOR_REPR_SURFACE_ERROR_COEFFICIENTS,
                c"wp_color_representation_surface_v1: unsupported coefficients/range".as_ptr(),
            );
            return;
        };
        let pending = &mut (*(*surf_rec).surface).pending_color_representation;
        if pending.coefficients != Some(decoded) {
            log::debug!(
                "wp_color_representation_v1: surface={:p} coefficients={:?} range={:?}",
                (*surf_rec).surface,
                decoded.0,
                decoded.1
            );
        }
        pending.coefficients = Some(decoded);
    }
}

unsafe extern "C" fn color_repr_set_chroma_location(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    chroma_location: u32,
) {
    unsafe {
        let surf_rec = ffi::wl_resource_get_user_data(resource) as *mut ColorReprSurfaceRec;
        if surf_rec.is_null() || (*surf_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                COLOR_REPR_SURFACE_ERROR_INERT,
                c"wp_color_representation_surface_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        let Some(loc) = decode_chroma_location(chroma_location) else {
            ffi::wl_resource_post_error(
                resource,
                COLOR_REPR_SURFACE_ERROR_CHROMA_LOCATION,
                c"wp_color_representation_surface_v1: invalid chroma_location".as_ptr(),
            );
            return;
        };
        (*(*surf_rec).surface)
            .pending_color_representation
            .chroma_location = Some(loc);
    }
}

unsafe extern "C" fn color_repr_surface_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn color_repr_surface_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let surf_rec = ffi::wl_resource_get_user_data(resource) as *mut ColorReprSurfaceRec;
        if surf_rec.is_null() {
            return;
        }
        if !(*surf_rec).surface.is_null() {
            let surface = (*surf_rec).surface;
            if (*surface).color_representation_res == resource {
                (*surface).color_representation_res = std::ptr::null_mut();
                (*surface).pending_color_representation = ColorRepresentation::default();
            }
        }
        drop(Box::from_raw(surf_rec));
    }
}

pub(crate) unsafe fn color_representation_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).color_representation_res.is_null() {
            return;
        }
        let surf_rec = ffi::wl_resource_get_user_data((*surface).color_representation_res)
            as *mut ColorReprSurfaceRec;
        if !surf_rec.is_null() {
            (*surf_rec).surface = std::ptr::null_mut();
        }
        (*surface).color_representation_res = std::ptr::null_mut();
    }
}
