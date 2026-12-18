use crate::*;
use std::collections::HashSet;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};

// ----- zwp_linux_dmabuf_v1 ------------------------------------------------

/// DRM fourccs advertised to clients. ARGB8888 and ABGR8888 are the two
/// 32-bit-per-pixel byte orderings clients actually use; the X-variants are
/// the alpha-undefined counterparts (the server forces alpha opaque).
const DRM_FORMAT_ARGB8888: u32 = 0x3432_5241;
const DRM_FORMAT_XRGB8888: u32 = 0x3432_5258;
const DRM_FORMAT_ABGR8888: u32 = 0x3432_4241;
const DRM_FORMAT_XBGR8888: u32 = 0x3432_4258;
/// DRM modifier advertised. gfx imports an explicit single-plane layout, so
/// do not advertise INVALID/implicit and let clients select a layout we cannot
/// validate or sample.
const DRM_FORMAT_MOD_LINEAR: u64 = 0;
/// `zwp_linux_dmabuf_feedback_v1_tranche_flags.scanout` from the stable
/// linux-dmabuf v1 protocol XML.
const ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS_SCANOUT: u32 = 1;
/// `zwp_linux_dmabuf_feedback_v1_tranche_flags.sampling` (since v6).
const ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS_SAMPLING: u32 = 2;
/// `zwp_linux_buffer_params_v1.error.invalid_dev_t_size` (since v6).
const ZWP_LINUX_BUFFER_PARAMS_V1_ERROR_INVALID_DEV_T_SIZE: u32 = 8;

// Linux memfd flags and seals. The feedback format table becomes immutable
// before its fd is transferred to libwayland/client code.
const MFD_CLOEXEC_AND_ALLOW_SEALING: u32 = 3;
const F_SEAL_SEAL: i32 = 0x0001;
const F_SEAL_SHRINK: i32 = 0x0002;
const F_SEAL_GROW: i32 = 0x0004;
const F_SEAL_WRITE: i32 = 0x0008;
const F_ADD_SEALS: i32 = 1033;

/// One live v4 feedback subscription. Per-surface subscriptions resolve the
/// output the surface predominantly occupies and target that output's scanout
/// GPU (`target_device`) in their preferred SCANOUT tranche (ADR-0276).
#[derive(Clone)]
pub(crate) struct DmabufFeedbackResource {
    resource: *mut ffi::wl_resource,
    surface: Option<usize>,
    last_signature: Option<DmabufFeedbackSignature>,
}

/// The dynamic part of the feedback stream as clients actually observe it.
/// Renderer formats and MAIN_DEVICE are immutable for a Server lifetime; only
/// the preferred KMS scanout tranche changes after hotplug/reconfigure or when
/// a surface moves across GPU scanout devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DmabufFeedbackSignature {
    pub(crate) scanout_device: Option<u64>,
    pub(crate) scanout_indices: Vec<u16>,
}

unsafe extern "C" {
    fn memfd_create(name: *const std::os::raw::c_char, flags: u32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}

static DMABUF_IMPL: ffi::zwp_linux_dmabuf_v1_interface_impl =
    ffi::zwp_linux_dmabuf_v1_interface_impl {
        destroy: res_destroy,
        create_params: dmabuf_create_params,
        get_default_feedback: dmabuf_get_default_feedback,
        get_surface_feedback: dmabuf_get_surface_feedback,
    };

static FEEDBACK_IMPL: ffi::zwp_linux_dmabuf_feedback_v1_interface_impl =
    ffi::zwp_linux_dmabuf_feedback_v1_interface_impl {
        destroy: res_destroy,
    };

static PARAMS_IMPL: ffi::zwp_linux_buffer_params_v1_interface_impl =
    ffi::zwp_linux_buffer_params_v1_interface_impl {
        destroy: res_destroy,
        add: params_add,
        create: params_create,
        create_immed: params_create_immed,
        set_sampling_device: params_set_sampling_device,
    };

pub(crate) static WL_BUFFER_IMPL: ffi::wl_buffer_interface_impl = ffi::wl_buffer_interface_impl {
    destroy: res_destroy,
};

pub(crate) unsafe extern "C" fn dmabuf_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_bound_resource_create(
            client,
            &ffi::zwp_linux_dmabuf_v1_interface,
            version,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &DMABUF_IMPL as *const _ as *const c_void,
            data,
            None,
        );

        // v4 clients receive this information through feedback objects. The
        // legacy events are forbidden starting at v4.
        if version >= 4 {
            return;
        }

        // Advertise the renderer's real format/modifier table so legacy
        // clients
        // allocate GPU-optimal (tiled/compressed) buffers. A modifier set is
        // mandatory for correct performance: advertising only LINEAR forces
        // clients onto uncompressed, untiled layouts. Fall back to the four
        // 32-bit fourccs with LINEAR when no table is present (tests and any
        // path that bypassed the renderer query) so every client keeps working.
        let state = data as *mut State;
        let formats = if !state.is_null() && !(*state).dmabuf_formats.is_empty() {
            &(*state).dmabuf_formats
        } else {
            &[] as &[tessera_primitives::dmabuf::DmabufFormat]
        };
        if formats.is_empty() {
            for fmt in [
                DRM_FORMAT_ARGB8888,
                DRM_FORMAT_XRGB8888,
                DRM_FORMAT_ABGR8888,
                DRM_FORMAT_XBGR8888,
            ] {
                ffi::wl_resource_post_event(res, ffi::ZWP_LINUX_DMABUF_V1_FORMAT, fmt);
                if version >= 3 {
                    let hi = (DRM_FORMAT_MOD_LINEAR >> 32) as u32;
                    let lo = (DRM_FORMAT_MOD_LINEAR & 0xffff_ffff) as u32;
                    ffi::wl_resource_post_event(
                        res,
                        ffi::ZWP_LINUX_DMABUF_V1_MODIFIER,
                        fmt,
                        hi,
                        lo,
                    );
                }
            }
        } else {
            for entry in formats {
                let fmt = entry.fourcc;
                ffi::wl_resource_post_event(res, ffi::ZWP_LINUX_DMABUF_V1_FORMAT, fmt);
                if version >= 3 {
                    for &modifier in &entry.modifiers {
                        let hi = (modifier >> 32) as u32;
                        let lo = (modifier & 0xffff_ffff) as u32;
                        ffi::wl_resource_post_event(
                            res,
                            ffi::ZWP_LINUX_DMABUF_V1_MODIFIER,
                            fmt,
                            hi,
                            lo,
                        );
                    }
                }
            }
        }
    }
}

/// Flatten renderer capabilities into the native format-table order, removing
/// duplicates while preserving preference order. The LINEAR fallback mirrors
/// the legacy bind path used by tests and renderers without a queried table.
fn dmabuf_format_pairs(formats: &[tessera_primitives::dmabuf::DmabufFormat]) -> Vec<(u32, u64)> {
    let mut pairs = Vec::new();
    let mut seen = HashSet::new();
    if formats.is_empty() {
        for fourcc in [
            DRM_FORMAT_ARGB8888,
            DRM_FORMAT_XRGB8888,
            DRM_FORMAT_ABGR8888,
            DRM_FORMAT_XBGR8888,
        ] {
            pairs.push((fourcc, DRM_FORMAT_MOD_LINEAR));
        }
        return pairs;
    }

    for entry in formats {
        for &modifier in &entry.modifiers {
            let pair = (entry.fourcc, modifier);
            if seen.insert(pair) {
                pairs.push(pair);
            }
        }
    }
    pairs
}

/// Indices into the renderer's feedback table that are also accepted by all
/// active primary planes. Keeping the renderer table as the sole table makes
/// every advertised SCANOUT pair safe to import when direct scanout later
/// falls back to composition.
fn scanout_format_indices(
    renderer_pairs: &[(u32, u64)],
    scanout_formats: &[tessera_primitives::dmabuf::DmabufFormat],
) -> Vec<u16> {
    // Unlike the renderer table, an empty scanout table means "no KMS
    // capability available" and must not inherit the legacy LINEAR fallback.
    let scanout_pairs = scanout_formats
        .iter()
        .flat_map(|format| {
            format
                .modifiers
                .iter()
                .map(move |&modifier| (format.fourcc, modifier))
        })
        .collect::<HashSet<_>>();
    renderer_pairs
        .iter()
        .enumerate()
        .filter_map(|(index, pair)| scanout_pairs.contains(pair).then_some(index as u16))
        .collect()
}

fn feedback_signature(
    renderer_formats: &[tessera_primitives::dmabuf::DmabufFormat],
    scanout_formats: &[tessera_primitives::dmabuf::DmabufFormat],
    scanout_device: Option<u64>,
) -> DmabufFeedbackSignature {
    let mut renderer_pairs = dmabuf_format_pairs(renderer_formats);
    renderer_pairs.truncate(usize::from(u16::MAX) + 1);
    let scanout_indices = scanout_format_indices(&renderer_pairs, scanout_formats);
    let Some(scanout_device) = scanout_device else {
        return DmabufFeedbackSignature {
            scanout_device: None,
            scanout_indices: Vec::new(),
        };
    };
    if scanout_indices.is_empty() {
        DmabufFeedbackSignature {
            scanout_device: None,
            scanout_indices,
        }
    } else {
        DmabufFeedbackSignature {
            scanout_device: Some(scanout_device),
            scanout_indices,
        }
    }
}

/// Serialize the linux-dmabuf v4 table ABI: u32 fourcc, four zero padding
/// bytes, u64 modifier, all in native endianness.
fn format_table_bytes(pairs: &[(u32, u64)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(pairs.len() * 16);
    for &(fourcc, modifier) in pairs {
        bytes.extend_from_slice(&fourcc.to_ne_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&modifier.to_ne_bytes());
    }
    bytes
}

fn sealed_format_table_fd(bytes: &[u8]) -> std::io::Result<std::fs::File> {
    let fd = unsafe {
        memfd_create(
            c"tessera-dmabuf-feedback".as_ptr(),
            MFD_CLOEXEC_AND_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }

    // SAFETY: `fd` is newly created and exclusively owned here. Returning
    // `File` ensures the fd is closed after `wl_resource_post_event` dups it.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(bytes)?;
    let seals = F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
    if unsafe { fcntl(file.as_raw_fd(), F_ADD_SEALS, seals) } < 0 {
        log::warn!(
            "[dmabuf] format-table memfd sealing failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(file)
}

fn borrowed_wl_array<T>(values: &[T]) -> ffi::wl_array {
    ffi::wl_array {
        size: std::mem::size_of_val(values),
        alloc: std::mem::size_of_val(values),
        data: if values.is_empty() {
            std::ptr::null_mut()
        } else {
            values.as_ptr().cast_mut().cast()
        },
    }
}

/// Resolve the `(target_device, scanout_formats)` for one connector, or the
/// session default when the connector is unknown (`None`). Pure over state so
/// per-surface resolution can be unit-tested without live protocol objects.
pub(crate) fn feedback_scanout_target_for_connector<'a>(
    state: &'a State,
    connector: Option<&str>,
) -> (Option<u64>, &'a [tessera_primitives::dmabuf::DmabufFormat]) {
    if let Some(connector) = connector
        && let Some((dev_id, formats)) = state.dmabuf_output_scanout.get(connector)
    {
        return (Some(*dev_id), formats.as_slice());
    }
    (
        state.dmabuf_scanout_device,
        state.dmabuf_scanout_formats.as_slice(),
    )
}

/// Resolve the `(target_device, scanout_formats)` for one feedback object:
/// per-surface feedback targets the scanout GPU of the output the surface's
/// owning window currently occupies (ADR-0276, `[INV-ARCH-173]`), falling back
/// to the session's default scanout device when absent.
pub(crate) fn resolve_feedback_scanout_target(
    state: &State,
    surface_res_id: Option<usize>,
) -> (Option<u64>, &[tessera_primitives::dmabuf::DmabufFormat]) {
    let connector = surface_res_id
        .filter(|_| !state.dmabuf_output_scanout.is_empty())
        .and_then(|surface_id| {
            // Validate `surface_id` against live surfaces before dereferencing.
            let surface_ptr = state
                .live_surfaces_pub()
                .find(|&p| unsafe { (*p).resource as usize == surface_id })?;
            let root = unsafe { crate::surface_root_toplevel(surface_ptr) };
            if root.is_null() {
                return None;
            }
            crate::human_output_connector_for_window(state, unsafe { (*root).window.id })
        });
    feedback_scanout_target_for_connector(state, connector)
}

/// Send one complete linux-dmabuf feedback batch. Clients keep their previous
/// feedback current until the final DONE, so rebuilding the sealed table
/// before posting the first event makes an allocation failure non-destructive.
unsafe fn send_dmabuf_feedback_for(
    feedback: *mut ffi::wl_resource,
    surface_res_id: Option<usize>,
    state: &State,
) -> Option<DmabufFeedbackSignature> {
    unsafe {
        let Some(main_device) = state.dmabuf_main_device else {
            log::error!("[dmabuf] v4 feedback requested without a main DRM device");
            return None;
        };

        let mut pairs = dmabuf_format_pairs(&state.dmabuf_formats);
        // tranche indices are native-endian u16 values.
        let max_pairs = usize::from(u16::MAX) + 1;
        if pairs.len() > max_pairs {
            log::warn!(
                "[dmabuf] truncating feedback format table from {} to {max_pairs} entries",
                pairs.len()
            );
            pairs.truncate(max_pairs);
        }
        if pairs.is_empty() {
            log::error!("[dmabuf] renderer exposed no usable format/modifier pairs");
            return None;
        }
        let table = format_table_bytes(&pairs);
        let Ok(table_size) = u32::try_from(table.len()) else {
            log::error!(
                "[dmabuf] feedback format table size {} exceeds u32",
                table.len()
            );
            return None;
        };
        let table_file = match sealed_format_table_fd(&table) {
            Ok(file) => file,
            Err(error) => {
                log::error!("[dmabuf] cannot create feedback format table: {error}");
                return None;
            }
        };

        // libwayland dups the fd when marshalling the event and does not close
        // the caller's fd, so `table_file` is dropped right after posting.
        ffi::wl_resource_post_event(
            feedback,
            ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_FORMAT_TABLE,
            table_file.as_raw_fd(),
            table_size,
        );
        drop(table_file);

        // `dev_t` is sent as an opaque native byte array. MAIN_DEVICE names
        // the renderer; a preferred SCANOUT tranche below targets the output's
        // scanout GPU (which may differ on multi-GPU systems, ADR-0276).
        let main_device_bytes = [main_device];
        let mut main_device_array = borrowed_wl_array(&main_device_bytes);
        ffi::wl_resource_post_event(
            feedback,
            ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_MAIN_DEVICE,
            &mut main_device_array as *mut ffi::wl_array,
        );

        let (scanout_device, scanout_formats) =
            resolve_feedback_scanout_target(state, surface_res_id);
        let sig = feedback_signature(&state.dmabuf_formats, scanout_formats, scanout_device);
        if let Some(target_device) = sig.scanout_device
            && !sig.scanout_indices.is_empty()
        {
            let scanout_device_bytes = [target_device];
            let mut scanout_device_array = borrowed_wl_array(&scanout_device_bytes);
            ffi::wl_resource_post_event(
                feedback,
                ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_TARGET_DEVICE,
                &mut scanout_device_array as *mut ffi::wl_array,
            );
            ffi::wl_resource_post_event(
                feedback,
                ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS,
                ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS_SCANOUT,
            );
            let mut scanout_indices_array = borrowed_wl_array(&sig.scanout_indices);
            ffi::wl_resource_post_event(
                feedback,
                ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FORMATS,
                &mut scanout_indices_array as *mut ffi::wl_array,
            );
            ffi::wl_resource_post_event(feedback, ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_DONE);
        }

        // Mandatory renderer fallback: every entry in the table remains
        // sampleable/importable even when scanout is unavailable at runtime.
        let renderer_flags = if ffi::wl_resource_get_version(feedback) >= 6 {
            ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS_SAMPLING
        } else {
            0u32
        };
        ffi::wl_resource_post_event(
            feedback,
            ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_TARGET_DEVICE,
            &mut main_device_array as *mut ffi::wl_array,
        );
        ffi::wl_resource_post_event(
            feedback,
            ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS,
            renderer_flags,
        );

        let indices = (0..pairs.len())
            .map(|index| index as u16)
            .collect::<Vec<_>>();
        let mut indices_array = borrowed_wl_array(&indices);
        ffi::wl_resource_post_event(
            feedback,
            ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FORMATS,
            &mut indices_array as *mut ffi::wl_array,
        );
        ffi::wl_resource_post_event(feedback, ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_DONE);
        ffi::wl_resource_post_event(feedback, ffi::ZWP_LINUX_DMABUF_FEEDBACK_V1_DONE);
        Some(sig)
    }
}

unsafe extern "C" fn feedback_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut State;
        let Some(state) = state.as_mut() else {
            return;
        };
        state
            .dmabuf_feedback_resources
            .retain(|feedback| feedback.resource != resource);
    }
}

unsafe fn create_dmabuf_feedback(
    client: *mut ffi::wl_client,
    dmabuf: *mut ffi::wl_resource,
    id: u32,
    surface: Option<*mut ffi::wl_resource>,
) {
    unsafe {
        let feedback = ffi::checked_child_resource_create(
            client,
            dmabuf,
            &ffi::zwp_linux_dmabuf_feedback_v1_interface,
            id,
        );
        if feedback.is_null() {
            return;
        }

        let state = ffi::wl_resource_get_user_data(dmabuf) as *mut State;
        ffi::wl_resource_set_implementation(
            feedback,
            &FEEDBACK_IMPL as *const _ as *const c_void,
            state.cast(),
            Some(feedback_resource_destroy),
        );
        let Some(state) = state.as_mut() else {
            log::error!("[dmabuf] feedback requested without compositor state");
            ffi::wl_resource_destroy(feedback);
            return;
        };
        let surface_id = surface.map(|surface| surface as usize);
        let Some(sig) = send_dmabuf_feedback_for(feedback, surface_id, state) else {
            ffi::wl_resource_destroy(feedback);
            return;
        };
        state
            .dmabuf_feedback_resources
            .push(DmabufFeedbackResource {
                resource: feedback,
                surface: surface_id,
                last_signature: Some(sig),
            });
    }
}

unsafe extern "C" fn dmabuf_get_default_feedback(
    client: *mut ffi::wl_client,
    dmabuf: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe { create_dmabuf_feedback(client, dmabuf, id, None) };
}

unsafe extern "C" fn dmabuf_get_surface_feedback(
    client: *mut ffi::wl_client,
    dmabuf: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
) {
    // Surface feedback currently carries the same safe renderer/primary-plane
    // intersection as default feedback. Its identity is retained so future
    // per-surface tranche ordering does not require a lifecycle redesign.
    unsafe { create_dmabuf_feedback(client, dmabuf, id, Some(surface)) };
}

impl Server {
    /// Replace the preferred KMS scanout capabilities and update every live
    /// linux-dmabuf v4 feedback subscription. A semantically identical set
    /// (including reordered/duplicated modifiers) is a no-op, avoiding churn
    /// and needless Firefox buffer-pool reallocation after benign output
    /// refreshes.
    pub fn update_dmabuf_feedback(
        &mut self,
        scanout_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        scanout_device: Option<u64>,
    ) -> bool {
        let previous = feedback_signature(
            &self.state.dmabuf_formats,
            &self.state.dmabuf_scanout_formats,
            self.state.dmabuf_scanout_device,
        );
        let next = feedback_signature(&self.state.dmabuf_formats, &scanout_formats, scanout_device);

        self.state.dmabuf_scanout_formats = scanout_formats;
        self.state.dmabuf_scanout_device = scanout_device;
        if previous == next {
            return false;
        }
        let _ = self.refresh_surface_dmabuf_feedback();
        true
    }

    /// Replace the per-output `(scanout_dev_id, primary_plane_formats)` map
    /// used by per-surface `linux-dmabuf` v4 feedback (ADR-0276) and re-send
    /// feedback to any surface whose target scanout device or modifier set
    /// changed.
    pub fn set_output_dmabuf_scanout(
        &mut self,
        outputs: std::collections::HashMap<
            String,
            (u64, Vec<tessera_primitives::dmabuf::DmabufFormat>),
        >,
    ) -> bool {
        self.state.dmabuf_output_scanout = outputs;
        self.refresh_surface_dmabuf_feedback()
    }

    /// Re-evaluate every live `linux-dmabuf` v4 feedback object and re-send
    /// feedback only to objects whose resolved `(target_device, scanout_indices)`
    /// changed (e.g. a window moved from the iGPU panel to a dGPU monitor,
    /// ADR-0276, `[INV-ARCH-173]`).
    pub fn refresh_surface_dmabuf_feedback(&mut self) -> bool {
        let mut updates: Vec<(
            usize,
            *mut ffi::wl_resource,
            Option<usize>,
            DmabufFeedbackSignature,
        )> = Vec::new();
        for (idx, feedback) in self.state.dmabuf_feedback_resources.iter().enumerate() {
            let (scanout_device, scanout_formats) =
                resolve_feedback_scanout_target(self.state.as_ref(), feedback.surface);
            let next =
                feedback_signature(&self.state.dmabuf_formats, scanout_formats, scanout_device);
            if feedback.last_signature.as_ref() != Some(&next) {
                updates.push((idx, feedback.resource, feedback.surface, next));
            }
        }
        if updates.is_empty() {
            return false;
        }
        for (idx, resource, surface, _) in updates {
            let sent = unsafe { send_dmabuf_feedback_for(resource, surface, self.state.as_ref()) };
            if let Some(sig) = sent {
                if let Some(entry) = self.state.dmabuf_feedback_resources.get_mut(idx) {
                    entry.last_signature = Some(sig);
                }
            } else {
                log::warn!("[dmabuf] could not refresh a live feedback object");
            }
        }
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
        true
    }
}

unsafe extern "C" fn dmabuf_create_params(
    client: *mut ffi::wl_client,
    dmabuf: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let params = ffi::checked_child_resource_create(
            client,
            dmabuf,
            &ffi::zwp_linux_buffer_params_v1_interface,
            id,
        );
        if params.is_null() {
            return;
        }
        let state = ffi::wl_resource_get_user_data(dmabuf) as *mut State;
        let acc = Box::into_raw(Box::new(DmabufBuffer::empty(state)));
        ffi::wl_resource_set_implementation(
            params,
            &PARAMS_IMPL as *const _ as *const c_void,
            acc as *mut c_void,
            Some(params_resource_destroy),
        );
    }
}

unsafe extern "C" fn params_add(
    _client: *mut ffi::wl_client,
    params: *mut ffi::wl_resource,
    fd: i32,
    plane_idx: u32,
    offset: u32,
    stride: u32,
    mod_hi: u32,
    mod_lo: u32,
) {
    unsafe {
        let acc = ffi::wl_resource_get_user_data(params) as *mut DmabufBuffer;
        let idx = plane_idx as usize;
        if acc.is_null() || idx >= tessera_primitives::dmabuf::MAX_DMABUF_PLANES {
            if fd >= 0 {
                libc_close(fd);
            }
            return;
        }
        let modifier = ((mod_hi as u64) << 32) | (mod_lo as u64);
        if (*acc).have_modifier && (*acc).modifier != modifier {
            (*acc).modifier_mismatch = true;
        } else {
            (*acc).modifier = modifier;
            (*acc).have_modifier = true;
        }
        if idx == 0 {
            if (*acc).have_plane && (*acc).fd >= 0 {
                libc_close((*acc).fd);
            }
            (*acc).fd = fd;
            (*acc).offset = offset;
            (*acc).stride = stride;
            (*acc).have_plane = true;
        } else {
            let slot = &mut (*acc).extra_planes[idx - 1];
            if let Some(prev) = slot.take()
                && prev.fd >= 0
            {
                libc_close(prev.fd);
            }
            *slot = Some(tessera_primitives::dmabuf::DmabufPlane { fd, offset, stride });
        }
    }
}

/// Finalize an accumulated params object into a `wl_buffer`. `id` may be 0 to
/// have the server allocate the id (the `create` path posts `created`), or a
/// client-supplied id (`create_immed`). Returns the new buffer resource.
unsafe fn params_finalize(
    client: *mut ffi::wl_client,
    params: *mut ffi::wl_resource,
    id: u32,
    width: i32,
    height: i32,
    format: u32,
) -> *mut ffi::wl_resource {
    unsafe {
        let acc = ffi::wl_resource_get_user_data(params) as *mut DmabufBuffer;
        if acc.is_null()
            || !(*acc).have_plane
            || (*acc).modifier_mismatch
            || width <= 0
            || height <= 0
        {
            return std::ptr::null_mut();
        }
        // Reject non-contiguous plane indices (e.g. plane 0 + plane 2 without plane 1).
        let mut saw_none = false;
        for plane in &(*acc).extra_planes {
            if plane.is_none() {
                saw_none = true;
            } else if saw_none {
                return std::ptr::null_mut();
            }
        }
        (*acc).width = width;
        (*acc).height = height;
        (*acc).drm_format = format;

        let buffer = ffi::checked_fixed_v1_resource_create(client, &ffi::wl_buffer_interface, id);
        if buffer.is_null() {
            return std::ptr::null_mut();
        }
        // Transfer ownership of the DmabufBuffer from params to the buffer.
        ffi::wl_resource_set_user_data(params, std::ptr::null_mut());
        ffi::wl_resource_set_implementation(
            buffer,
            &WL_BUFFER_IMPL as *const _ as *const c_void,
            acc as *mut c_void,
            Some(buffer_resource_destroy),
        );
        (*acc).resource = buffer;
        buffer
    }
}

unsafe extern "C" fn params_create(
    client: *mut ffi::wl_client,
    params: *mut ffi::wl_resource,
    width: i32,
    height: i32,
    format: u32,
    _flags: u32,
) {
    unsafe {
        let buffer = params_finalize(client, params, 0, width, height, format);
        if buffer.is_null() {
            ffi::wl_resource_post_event(params, ffi::ZWP_LINUX_BUFFER_PARAMS_V1_FAILED);
        } else {
            ffi::wl_resource_post_event(params, ffi::ZWP_LINUX_BUFFER_PARAMS_V1_CREATED, buffer);
        }
    }
}

unsafe extern "C" fn params_create_immed(
    client: *mut ffi::wl_client,
    params: *mut ffi::wl_resource,
    buffer_id: u32,
    width: i32,
    height: i32,
    format: u32,
    _flags: u32,
) {
    unsafe {
        // Protocol: create_immed failure is fatal to the client. The async `create`
        // path can post `failed` and recover; create_immed cannot. Post the
        // protocol error rather than leaving the client's new-id dangling.
        let buffer = params_finalize(client, params, buffer_id, width, height, format);
        if buffer.is_null() {
            ffi::wl_resource_post_error(
                params,
                ffi::ZWP_LINUX_BUFFER_PARAMS_V1_ERROR_INVALID_WL_BUFFER,
                c"create_immed: missing plane or invalid dimensions".as_ptr(),
            );
        }
    }
}

unsafe extern "C" fn params_set_sampling_device(
    _client: *mut ffi::wl_client,
    params: *mut ffi::wl_resource,
    device: *mut ffi::wl_array,
) {
    unsafe {
        if device.is_null()
            || (*device).size != std::mem::size_of::<u64>()
            || (*device).data.is_null()
        {
            ffi::wl_resource_post_error(
                params,
                ZWP_LINUX_BUFFER_PARAMS_V1_ERROR_INVALID_DEV_T_SIZE,
                c"set_sampling_device: device array must contain a dev_t (8 bytes)".as_ptr(),
            );
            return;
        }
        // Validated dev_t hint. Single-GPU and multi-GPU import paths in the
        // compositor already accept buffers across all renderer-supported
        // devices; non-advertised devices are not a protocol error per spec.
        let _dev = std::ptr::read_unaligned((*device).data as *const u64);
    }
}

unsafe extern "C" fn params_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let acc = ffi::wl_resource_get_user_data(resource) as *mut DmabufBuffer;
        if !acc.is_null() {
            drop(Box::from_raw(acc));
        }
    }
}

unsafe extern "C" fn buffer_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let db = ffi::wl_resource_get_user_data(resource) as *mut DmabufBuffer;
        if !db.is_null() {
            let state = (*db).state;
            if !state.is_null() {
                for surface in (*state).live_surfaces() {
                    (*surface).forget_dmabuf_resource(resource);
                }
                for retired in &mut (*state).retired_buffer_releases {
                    if retired.buffer == resource {
                        retired.buffer = std::ptr::null_mut();
                    }
                }
            }
            drop(Box::from_raw(db));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_table_has_native_16_byte_entries_and_zero_padding() {
        let pairs = [
            (DRM_FORMAT_XRGB8888, 0x0102_0304_0506_0708),
            (DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR),
        ];
        let bytes = format_table_bytes(&pairs);
        assert_eq!(bytes.len(), 32);
        assert_eq!(&bytes[0..4], &DRM_FORMAT_XRGB8888.to_ne_bytes());
        assert_eq!(&bytes[4..8], &[0; 4]);
        assert_eq!(&bytes[8..16], &0x0102_0304_0506_0708u64.to_ne_bytes());
        assert_eq!(&bytes[16..20], &DRM_FORMAT_ARGB8888.to_ne_bytes());
        assert_eq!(&bytes[20..24], &[0; 4]);
        assert_eq!(&bytes[24..32], &DRM_FORMAT_MOD_LINEAR.to_ne_bytes());
    }

    #[test]
    fn feedback_pairs_preserve_order_and_remove_duplicates() {
        let formats = vec![
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_XRGB8888,
                modifiers: vec![5, 0, 5],
            },
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_ARGB8888,
                modifiers: vec![0],
            },
        ];
        assert_eq!(
            dmabuf_format_pairs(&formats),
            vec![
                (DRM_FORMAT_XRGB8888, 5),
                (DRM_FORMAT_XRGB8888, 0),
                (DRM_FORMAT_ARGB8888, 0),
            ]
        );
    }

    #[test]
    fn scanout_indices_are_renderer_ordered_and_intersected() {
        let renderer_pairs = vec![
            (DRM_FORMAT_XRGB8888, 5),
            (DRM_FORMAT_XRGB8888, 0),
            (DRM_FORMAT_ARGB8888, 9),
            (DRM_FORMAT_ARGB8888, 0),
        ];
        let scanout_formats = vec![
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_ARGB8888,
                modifiers: vec![9, 77],
            },
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_XRGB8888,
                modifiers: vec![0],
            },
        ];
        assert_eq!(
            scanout_format_indices(&renderer_pairs, &scanout_formats),
            vec![1, 2],
            "only renderer-importable scanout pairs survive, in renderer preference order"
        );
    }

    #[test]
    fn empty_scanout_intersection_produces_no_preferred_tranche_indices() {
        let renderer_pairs = vec![(DRM_FORMAT_XRGB8888, 5)];
        let scanout_formats = vec![tessera_primitives::dmabuf::DmabufFormat {
            fourcc: DRM_FORMAT_ARGB8888,
            modifiers: vec![5],
        }];
        assert!(scanout_format_indices(&renderer_pairs, &scanout_formats).is_empty());
        assert!(scanout_format_indices(&renderer_pairs, &[]).is_empty());
    }

    #[test]
    fn feedback_signature_is_semantic_and_renderer_ordered() {
        let renderer = vec![
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_XRGB8888,
                modifiers: vec![5, 0],
            },
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_ARGB8888,
                modifiers: vec![9],
            },
        ];
        let first = vec![
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_ARGB8888,
                modifiers: vec![9],
            },
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_XRGB8888,
                modifiers: vec![0, 5],
            },
        ];
        let reordered_with_duplicates = vec![
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_XRGB8888,
                modifiers: vec![5, 5, 0],
            },
            tessera_primitives::dmabuf::DmabufFormat {
                fourcc: DRM_FORMAT_ARGB8888,
                modifiers: vec![9, 9],
            },
        ];

        assert_eq!(
            feedback_signature(&renderer, &first, Some(10)),
            feedback_signature(&renderer, &reordered_with_duplicates, Some(10)),
            "KMS enumeration order and duplicate modifiers must not trigger a new feedback batch"
        );
        assert_ne!(
            feedback_signature(&renderer, &first, Some(10)),
            feedback_signature(&renderer, &first, Some(11)),
            "a changed target device changes an advertised scanout tranche"
        );
    }

    #[test]
    fn feedback_signature_ignores_device_without_scanout_intersection() {
        let renderer = vec![tessera_primitives::dmabuf::DmabufFormat {
            fourcc: DRM_FORMAT_XRGB8888,
            modifiers: vec![5],
        }];
        let unsupported = vec![tessera_primitives::dmabuf::DmabufFormat {
            fourcc: DRM_FORMAT_ARGB8888,
            modifiers: vec![5],
        }];

        assert_eq!(
            feedback_signature(&renderer, &unsupported, Some(10)),
            feedback_signature(&renderer, &[], Some(11)),
            "no scanout tranche is emitted in either case, so client-visible feedback is unchanged"
        );
        assert_eq!(
            feedback_signature(&renderer, &renderer, None),
            feedback_signature(&renderer, &[], Some(11)),
            "format indices cannot be advertised without a target device"
        );
    }
}
