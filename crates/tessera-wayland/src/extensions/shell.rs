//! `tessera_shell_v1`: the private panel role of the supervised desktop shell
//! (ADR-0297).
//!
//! Admission is bound to the connection the compositor created for the
//! current shell generation (`[INV-ARCH-176]`): the global is filtered from
//! every other client and `get_panel` re-checks the requesting client. A
//! disconnect, a replacement or a destroyed role object withdraws the panel's
//! pixels, reservation and keyboard focus (`[INV-ARCH-177]`).

use super::*;

/// Edge space the panel withholds from the work area, in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShellReservation {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

impl ShellReservation {
    /// Clamp each edge so the remaining work area of `size` is never empty.
    fn clamped_to(self, size: tessera_primitives::Size) -> Self {
        let w = size.w.max(1);
        let h = size.h.max(1);
        let top = self.top.clamp(0, h - 1);
        let bottom = self.bottom.clamp(0, h - 1 - top);
        let left = self.left.clamp(0, w - 1);
        let right = self.right.clamp(0, w - 1 - left);
        Self {
            top,
            right,
            bottom,
            left,
        }
    }
}

/// Kind of a transient system reading (`tessera_shell_panel_v1.osd_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellOsdKind {
    Battery = 0,
    Wireless = 1,
    Bluetooth = 2,
    Output = 3,
    Volume = 4,
    Brightness = 5,
}

/// One transient system reading for the shell (`show_osd`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOsd {
    pub kind: ShellOsdKind,
    pub title: String,
    pub detail: Option<String>,
    pub level: Option<u8>,
    pub critical: bool,
}

/// A presentation command only the compositor can originate: a key binding,
/// a hot zone or a policy observation (ADR-0297). Commands are presentation:
/// a shell that is absent or not yet bound simply misses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellCommand {
    ShowOsd(ShellOsd),
    ShowGlance,
    BatteryAlert {
        percent: u8,
        critical: bool,
    },
    Present {
        surface: ShellSurface,
        mode: ShellPresentMode,
    },
    CancelBatteryAlert,
    /// A hot zone summoned the dock on this slot.
    SummonDock(ShellHotZoneSlot),
    /// The modal escape chord: every shell modal takes its safe-negative exit.
    DismissModal,
}

/// A perimeter hot-zone slot (`summon_dock`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellHotZoneSlot {
    Top = 0,
    Bottom = 1,
    Left = 2,
    Right = 3,
    TopLeft = 4,
    TopRight = 5,
    BottomLeft = 6,
    BottomRight = 7,
}

/// A shell surface the compositor can address (`present`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellSurface {
    ControlCenter = 0,
    Pivot = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPresentMode {
    Toggle = 0,
    Open = 1,
    Close = 2,
}

/// A session transition the shell asked for (`session_action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellSessionAction {
    Lock,
    Suspend,
    Reboot,
    PowerOff,
}

/// The output edge the dock anchors to (`set_dock`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellDockEdge {
    Top,
    Bottom,
    Left,
    Right,
}

/// The dock facts compositor input policy follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellDock {
    pub edge: ShellDockEdge,
    pub expanded: bool,
}

/// A client window the compositor draws live into the panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellLivePreview {
    pub window: tessera_desktop::window::WindowId,
    /// Panel-local logical rectangle.
    pub rect: tessera_primitives::Rect,
    pub corner_radius: f32,
    pub opacity: f32,
    pub brightness: f32,
}

/// A rounded backdrop body reported in logical panel coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellBackdropBody {
    pub bounds: [f32; 4],
    pub radius: f32,
    pub opacity: f32,
}

fn parse_backdrop_bodies(bytes: &[u8]) -> Option<Vec<ShellBackdropBody>> {
    const RECORD_SIZE: usize = 6 * size_of::<f32>();
    if !bytes.len().is_multiple_of(RECORD_SIZE) || bytes.len() / RECORD_SIZE > 32 {
        return None;
    }
    bytes
        .chunks_exact(RECORD_SIZE)
        .map(|record| {
            let [x, y, w, h, radius, opacity] =
                std::array::from_fn(|index| read_f32(record, index * size_of::<f32>()));
            if ![x, y, w, h, radius, opacity]
                .into_iter()
                .all(f32::is_finite)
                || !(-32768.0..=32768.0).contains(&x)
                || !(-32768.0..=32768.0).contains(&y)
                || !(0.0 < w && w <= 32768.0 && 0.0 < h && h <= 32768.0)
                || !(0.0..=512.0).contains(&radius)
                || !(0.0..=1.0).contains(&opacity)
            {
                return None;
            }
            Some(ShellBackdropBody {
                bounds: [x, y, w, h],
                radius,
                opacity,
            })
        })
        .collect()
}

/// Record sizes and bounds of the array requests.
const MINIMIZE_RECORD: usize = 8 + 4 * 4;
const PREVIEW_RECORD: usize = 8 + 4 * 4 + 3 * 4;
const MAX_MINIMIZE_TARGETS: usize = 256;
const MAX_LIVE_PREVIEWS: usize = 32;

fn read_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]))
}

fn read_i32(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn read_f32(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn read_rect(bytes: &[u8], at: usize) -> Option<tessera_primitives::Rect> {
    let (w, h) = (read_i32(bytes, at + 8), read_i32(bytes, at + 12));
    (w >= 0 && h >= 0)
        .then(|| tessera_primitives::Rect::new(read_i32(bytes, at), read_i32(bytes, at + 4), w, h))
}

/// Parse `set_minimize_targets` records; `None` for a malformed array.
pub(crate) fn parse_minimize_targets(
    bytes: &[u8],
) -> Option<Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)>> {
    if !bytes.len().is_multiple_of(MINIMIZE_RECORD)
        || bytes.len() / MINIMIZE_RECORD > MAX_MINIMIZE_TARGETS
    {
        return None;
    }
    bytes
        .chunks_exact(MINIMIZE_RECORD)
        .map(|record| {
            Some((
                tessera_desktop::window::WindowId(read_u64(record, 0)),
                read_rect(record, 8)?,
            ))
        })
        .collect()
}

/// Parse `set_live_previews` records; `None` for a malformed array or a
/// non-finite value.
pub(crate) fn parse_live_previews(bytes: &[u8]) -> Option<Vec<ShellLivePreview>> {
    if !bytes.len().is_multiple_of(PREVIEW_RECORD)
        || bytes.len() / PREVIEW_RECORD > MAX_LIVE_PREVIEWS
    {
        return None;
    }
    bytes
        .chunks_exact(PREVIEW_RECORD)
        .map(|record| {
            let rect = read_rect(record, 8)?;
            let corner_radius = read_f32(record, 24);
            let opacity = read_f32(record, 28);
            let brightness = read_f32(record, 32);
            if ![corner_radius, opacity, brightness]
                .iter()
                .all(|value| value.is_finite())
            {
                return None;
            }
            Some(ShellLivePreview {
                window: tessera_desktop::window::WindowId(read_u64(record, 0)),
                rect,
                corner_radius: corner_radius.clamp(0.0, 512.0),
                opacity: opacity.clamp(0.0, 1.0),
                brightness: brightness.clamp(0.0, 1.0),
            })
        })
        .collect()
}

/// Whether the current shell generation is answering (ADR-0297). The
/// supervisor decides when to ping and how long to wait; the server only
/// reports what it can observe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellLiveness {
    /// No panel is bound yet.
    Unbound,
    /// Nothing was asked of the shell since its last answer.
    Idle,
    /// The shell holds the human seat's pointer or keyboard, or was sent a
    /// command since its last answer: a hang would now be visible.
    Engaged,
    /// A ping is unanswered.
    Awaiting,
}

/// A request from the current shell generation that the runtime executes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellRequest {
    Session(ShellSessionAction),
    /// Present the compositor's screenshot region selector.
    OpenScreenshotSelector,
}

#[derive(Default)]
struct PanelRect {
    pending: Option<tessera_primitives::Rect>,
    committed: Option<tessera_primitives::Rect>,
    visible: Option<tessera_primitives::Rect>,
}

impl PanelRect {
    fn commit(&mut self, staged: bool) {
        if let Some(rect) = self.pending.take() {
            self.committed = (!rect.is_empty()).then_some(rect);
        }
        if !staged {
            self.visible = self.committed;
        }
    }
}

pub(crate) struct ShellPanelRec {
    state: *mut State,
    resource: *mut ffi::wl_resource,
    surface: *mut SurfaceRec,
    pending_configures: Vec<(u32, tessera_primitives::Size)>,
    configured: Option<tessera_primitives::Size>,
    pending_reservation: Option<ShellReservation>,
    reservation: ShellReservation,
    pending_keyboard_exclusive: Option<bool>,
    pending_dock: Option<ShellDock>,
    dock: Option<ShellDock>,
    pending_immersive: Option<bool>,
    immersive: bool,
    pending_minimize_targets:
        Option<Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)>>,
    minimize_targets: Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)>,
    pending_live_previews: Option<Vec<ShellLivePreview>>,
    live_previews: Vec<ShellLivePreview>,
    pending_backdrop_bodies: Option<Vec<ShellBackdropBody>>,
    committed_backdrop_bodies: Option<Vec<ShellBackdropBody>>,
    backdrop_bodies: Vec<ShellBackdropBody>,
    paint_bounds: PanelRect,
    buffer_rect: PanelRect,
    keyboard_exclusive: bool,
    /// The serial of the unanswered ping, if any.
    ping: Option<u32>,
    /// A command was delivered since the last answered ping.
    engaged: bool,
    /// Whether the human seat's keyboard focus was moved onto the panel, and
    /// the focus to return to when it is released.
    holds_keyboard: bool,
    keyboard_restore: *mut ffi::wl_resource,
}

static SHELL_IMPL: ffi::tessera_shell_v1_interface_impl = ffi::tessera_shell_v1_interface_impl {
    destroy: crate::res_destroy,
    get_panel: shell_get_panel,
};

static SHELL_PANEL_IMPL: ffi::tessera_shell_panel_v1_interface_impl =
    ffi::tessera_shell_panel_v1_interface_impl {
        destroy: crate::res_destroy,
        ack_configure: shell_panel_ack_configure,
        set_reservation: shell_panel_set_reservation,
        set_keyboard_interactivity: shell_panel_set_keyboard_interactivity,
        session_action: shell_panel_session_action,
        open_builtin: shell_panel_open_builtin,
        set_dock: shell_panel_set_dock,
        set_immersive: shell_panel_set_immersive,
        set_minimize_targets: shell_panel_set_minimize_targets,
        set_live_previews: shell_panel_set_live_previews,
        pong: shell_panel_pong,
        set_backdrop_bodies: shell_panel_set_backdrop_bodies,
        set_paint_bounds: shell_panel_set_paint_bounds,
        set_buffer_rect: shell_panel_set_buffer_rect,
    };

/// Whether `client` is the connection attached for the current shell
/// generation.
pub(crate) unsafe fn is_shell_client(state: *const State, client: *const ffi::wl_client) -> bool {
    unsafe {
        !state.is_null()
            && !client.is_null()
            && !(*state).shell_client.is_null()
            && std::ptr::eq((*state).shell_client, client)
    }
}

pub(crate) unsafe extern "C" fn shell_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let state = data as *mut State;
        // The global filter hides the global from every other client, and
        // libwayland refuses a bind to a filtered global; this is the second
        // check of the same rule.
        if !is_shell_client(state, client) {
            return;
        }
        let res = ffi::checked_bound_resource_create(
            client,
            &ffi::tessera_shell_v1_interface,
            version,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &SHELL_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn shell_get_panel(
    client: *mut ffi::wl_client,
    manager: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(manager) as *mut State;
        let surface_rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if state.is_null() || surface_rec.is_null() || !is_shell_client(state, client) {
            return;
        }
        if !(*state).shell_panel.is_null() {
            ffi::wl_resource_post_error(
                manager,
                ffi::TESSERA_SHELL_V1_ERROR_ALREADY_CONSTRUCTED,
                c"this shell generation already has a panel".as_ptr(),
            );
            return;
        }
        if crate::surface_has_role(&*surface_rec)
            || (*surface_rec).mapped
            || (*surface_rec).pending_buffer_set
            || (*surface_rec).generation != 0
        {
            ffi::wl_resource_post_error(
                manager,
                ffi::TESSERA_SHELL_V1_ERROR_ROLE,
                c"wl_surface already has a role or content".as_ptr(),
            );
            return;
        }
        let res = ffi::checked_child_resource_create(
            client,
            manager,
            &ffi::tessera_shell_panel_v1_interface,
            id,
        );
        if res.is_null() {
            return;
        }
        let mut record = Box::new(ShellPanelRec {
            state,
            resource: res,
            surface: surface_rec,
            pending_configures: Vec::new(),
            configured: None,
            pending_reservation: None,
            reservation: ShellReservation::default(),
            pending_keyboard_exclusive: None,
            pending_dock: None,
            dock: None,
            pending_immersive: None,
            immersive: false,
            pending_minimize_targets: None,
            minimize_targets: Vec::new(),
            pending_live_previews: None,
            live_previews: Vec::new(),
            pending_backdrop_bodies: None,
            committed_backdrop_bodies: None,
            backdrop_bodies: Vec::new(),
            paint_bounds: PanelRect::default(),
            buffer_rect: PanelRect::default(),
            keyboard_exclusive: false,
            ping: None,
            engaged: false,
            holds_keyboard: false,
            keyboard_restore: std::ptr::null_mut(),
        });
        let record_ptr = record.as_mut() as *mut ShellPanelRec;
        ffi::wl_resource_set_implementation(
            res,
            &SHELL_PANEL_IMPL as *const _ as *const c_void,
            Box::into_raw(record) as *mut c_void,
            Some(shell_panel_resource_destroy),
        );
        (*surface_rec).shell_panel = record_ptr as *mut c_void;
        (*surface_rec).state = state;
        (*surface_rec).display = (*state).display;
        (*surface_rec).position = (*state).output_geometry.logical_rect().origin;
        (*state).shell_panel = record_ptr as *mut c_void;
        send_configure(record_ptr);
        log::info!("[server] shell panel role assigned");
    }
}

/// Send a configure for the primary output's current logical size.
unsafe fn send_configure(record: *mut ShellPanelRec) {
    unsafe {
        let state = (*record).state;
        let size = (*state).output_geometry.logical_size();
        let serial = ffi::wl_display_next_serial((*state).display);
        (*record).pending_configures.push((serial, size));
        ffi::wl_resource_post_event(
            (*record).resource,
            ffi::TESSERA_SHELL_PANEL_V1_CONFIGURE,
            serial,
            size.w.max(1) as u32,
            size.h.max(1) as u32,
        );
    }
}

unsafe extern "C" fn shell_panel_ack_configure(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    serial: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        let Some(index) = (*record)
            .pending_configures
            .iter()
            .position(|(candidate, _)| *candidate == serial)
        else {
            ffi::wl_resource_post_error(
                resource,
                ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_SERIAL,
                c"ack_configure names an unknown serial".as_ptr(),
            );
            return;
        };
        (*record).configured = (*record)
            .pending_configures
            .drain(..=index)
            .next_back()
            .map(|(_, size)| size);
    }
}

unsafe extern "C" fn shell_panel_set_reservation(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    top: i32,
    right: i32,
    bottom: i32,
    left: i32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        if top < 0 || right < 0 || bottom < 0 || left < 0 {
            ffi::wl_resource_post_error(
                resource,
                ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_RESERVATION,
                c"reservation edges must not be negative".as_ptr(),
            );
            return;
        }
        (*record).pending_reservation = Some(ShellReservation {
            top,
            right,
            bottom,
            left,
        });
    }
}

unsafe extern "C" fn shell_panel_set_keyboard_interactivity(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    mode: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        let exclusive = match mode {
            ffi::TESSERA_SHELL_PANEL_V1_KEYBOARD_INTERACTIVITY_NONE => false,
            ffi::TESSERA_SHELL_PANEL_V1_KEYBOARD_INTERACTIVITY_EXCLUSIVE => true,
            _ => {
                ffi::wl_resource_post_error(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_KEYBOARD_INTERACTIVITY,
                    c"unknown keyboard_interactivity".as_ptr(),
                );
                return;
            }
        };
        (*record).pending_keyboard_exclusive = Some(exclusive);
    }
}

unsafe extern "C" fn shell_panel_session_action(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    action: u32,
) {
    unsafe {
        let action = match action {
            0 => ShellSessionAction::Lock,
            1 => ShellSessionAction::Suspend,
            2 => ShellSessionAction::Reboot,
            3 => ShellSessionAction::PowerOff,
            _ => {
                ffi::wl_resource_post_error(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_SESSION_ACTION,
                    c"unknown session_action".as_ptr(),
                );
                return;
            }
        };
        queue_request(resource, ShellRequest::Session(action));
    }
}

unsafe extern "C" fn shell_panel_open_builtin(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    app: u32,
) {
    unsafe {
        let request = match app {
            0 => ShellRequest::OpenScreenshotSelector,
            _ => {
                ffi::wl_resource_post_error(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_BUILTIN,
                    c"unknown builtin".as_ptr(),
                );
                return;
            }
        };
        queue_request(resource, request);
    }
}

unsafe extern "C" fn shell_panel_set_dock(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    edge: u32,
    expanded: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        let edge = match edge {
            0 => ShellDockEdge::Top,
            1 => ShellDockEdge::Bottom,
            2 => ShellDockEdge::Left,
            3 => ShellDockEdge::Right,
            _ => {
                ffi::wl_resource_post_error(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_EDGE,
                    c"unknown edge".as_ptr(),
                );
                return;
            }
        };
        (*record).pending_dock = Some(ShellDock {
            edge,
            expanded: expanded != 0,
        });
    }
}

unsafe extern "C" fn shell_panel_set_immersive(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    immersive: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if !record.is_null() {
            (*record).pending_immersive = Some(immersive != 0);
        }
    }
}

unsafe fn array_bytes<'a>(array: *mut ffi::wl_array) -> &'a [u8] {
    unsafe {
        if array.is_null() || (*array).data.is_null() || (*array).size == 0 {
            &[]
        } else {
            std::slice::from_raw_parts((*array).data as *const u8, (*array).size)
        }
    }
}

unsafe extern "C" fn shell_panel_set_minimize_targets(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    array: *mut ffi::wl_array,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        match parse_minimize_targets(array_bytes(array)) {
            Some(targets) => (*record).pending_minimize_targets = Some(targets),
            None => ffi::wl_resource_post_error(
                resource,
                ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_ARRAY,
                c"malformed set_minimize_targets array".as_ptr(),
            ),
        }
    }
}

unsafe extern "C" fn shell_panel_set_live_previews(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    array: *mut ffi::wl_array,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        match parse_live_previews(array_bytes(array)) {
            Some(previews) => (*record).pending_live_previews = Some(previews),
            None => ffi::wl_resource_post_error(
                resource,
                ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_ARRAY,
                c"malformed set_live_previews array".as_ptr(),
            ),
        }
    }
}

unsafe extern "C" fn shell_panel_set_backdrop_bodies(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    array: *mut ffi::wl_array,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        match parse_backdrop_bodies(array_bytes(array)) {
            Some(bodies) => (*record).pending_backdrop_bodies = Some(bodies),
            None => ffi::wl_resource_post_error(
                resource,
                ffi::TESSERA_SHELL_PANEL_V1_ERROR_INVALID_ARRAY,
                c"malformed set_backdrop_bodies array".as_ptr(),
            ),
        }
    }
}

unsafe extern "C" fn shell_panel_set_paint_bounds(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if let Some(record) = record.as_mut() {
            record.paint_bounds.pending = Some(tessera_primitives::Rect::new(
                x,
                y,
                width.min(i32::MAX as u32) as i32,
                height.min(i32::MAX as u32) as i32,
            ));
        }
    }
}

unsafe extern "C" fn shell_panel_set_buffer_rect(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if let Some(record) = record.as_mut() {
            record.buffer_rect.pending = Some(tessera_primitives::Rect::new(
                x,
                y,
                width.min(i32::MAX as u32) as i32,
                height.min(i32::MAX as u32) as i32,
            ));
        }
    }
}

unsafe extern "C" fn shell_panel_pong(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    serial: u32,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if !record.is_null() && (*record).ping == Some(serial) {
            (*record).ping = None;
        }
    }
}

/// Queue a request for the runtime with bounded capacity.
unsafe fn queue_request(resource: *mut ffi::wl_resource, request: ShellRequest) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        let state = (*record).state;
        if (*state).shell_requests.len() < SHELL_REQUEST_CAPACITY {
            (*state).shell_requests.push_back(request);
        } else {
            log::warn!("[server] shell request queue full; dropping {request:?}");
        }
    }
}

/// Requests a shell generation may have outstanding between two iterations.
const SHELL_REQUEST_CAPACITY: usize = 32;

/// Publish the clip belonging to a newly readable panel buffer. A request
/// received after its commit still belongs to the next commit.
pub(crate) unsafe fn shell_panel_buffer_promoted(surface: *mut SurfaceRec) {
    unsafe {
        if let Some(panel) = ((*surface).shell_panel as *mut ShellPanelRec).as_mut() {
            panel.paint_bounds.visible = panel.paint_bounds.committed;
            panel.buffer_rect.visible = panel.buffer_rect.committed;
            if let Some(bodies) = panel.committed_backdrop_bodies.take() {
                panel.backdrop_bodies = bodies;
            }
            sync_keyboard(panel);
        }
    }
}

/// Latch the panel's double-buffered role state on `wl_surface.commit`.
pub(crate) unsafe fn shell_panel_surface_committed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).shell_panel.is_null() {
            return;
        }
        let record = (*surface).shell_panel as *mut ShellPanelRec;
        let staged = (*surface).staged_dmabuf.is_some();
        if ((*surface).mapped || staged) && (*record).configured.is_none() {
            ffi::wl_resource_post_error(
                (*record).resource,
                ffi::TESSERA_SHELL_PANEL_V1_ERROR_UNCONFIGURED_BUFFER,
                c"buffer committed before the first ack_configure".as_ptr(),
            );
            return;
        }
        let state = (*record).state;
        if let Some(reservation) = (*record).pending_reservation.take() {
            let reservation = reservation.clamped_to((*state).output_geometry.logical_size());
            if reservation != (*record).reservation {
                (*record).reservation = reservation;
                (*state).shell_revision = (*state).shell_revision.wrapping_add(1);
            }
        }
        if let Some(exclusive) = (*record).pending_keyboard_exclusive.take() {
            (*record).keyboard_exclusive = exclusive;
        }
        if let Some(dock) = (*record).pending_dock.take()
            && (*record).dock != Some(dock)
        {
            (*record).dock = Some(dock);
            (*state).shell_revision = (*state).shell_revision.wrapping_add(1);
        }
        if let Some(immersive) = (*record).pending_immersive.take() {
            (*record).immersive = immersive;
        }
        if let Some(targets) = (*record).pending_minimize_targets.take() {
            (*record).minimize_targets = targets;
        }
        if let Some(previews) = (*record).pending_live_previews.take() {
            (*record).live_previews = previews;
        }
        if let Some(bodies) = (*record).pending_backdrop_bodies.take() {
            (*record).committed_backdrop_bodies = Some(bodies);
        }
        if !staged && let Some(bodies) = (*record).committed_backdrop_bodies.take() {
            (*record).backdrop_bodies = bodies;
        }
        (*record).paint_bounds.commit(staged);
        (*record).buffer_rect.commit(staged);
        if !(*surface).mapped && !staged {
            (*record).backdrop_bodies.clear();
        }
        sync_keyboard(record);
    }
}

/// Move the human seat's keyboard focus onto the panel while it is mapped
/// with exclusive interactivity, and hand it back when that ends.
unsafe fn sync_keyboard(record: *mut ShellPanelRec) {
    unsafe {
        let state = (*record).state;
        let surface = (*record).surface;
        let wants = !surface.is_null()
            && (*surface).mapped
            && (*record).keyboard_exclusive
            && !(*state).shell_suppressed
            && !(*state).session_lock_phase.is_active();
        if wants == (*record).holds_keyboard {
            return;
        }
        let panel = surface_resource(record);
        let seat = crate::HUMAN_SEAT;
        if wants {
            let current = (*state)
                .seat_runtime(seat)
                .map_or(std::ptr::null_mut(), |runtime| runtime.keyboard_focus);
            (*record).keyboard_restore = if current == panel {
                std::ptr::null_mut()
            } else {
                current
            };
            (*record).holds_keyboard = true;
            (*state).pending_keyboard_focus.insert(
                seat,
                crate::DeferredKeyboardFocus {
                    target: panel,
                    restoring_from: std::ptr::null_mut(),
                },
            );
        } else {
            release_keyboard(record);
        }
    }
}

/// Return keyboard focus taken by the panel. A restoration is dropped at
/// apply time when focus has meanwhile moved to another mapped toplevel.
unsafe fn release_keyboard(record: *mut ShellPanelRec) {
    unsafe {
        if !(*record).holds_keyboard {
            return;
        }
        (*record).holds_keyboard = false;
        let state = (*record).state;
        let panel = surface_resource(record);
        let restore = std::mem::take(&mut (*record).keyboard_restore);
        let seat = crate::HUMAN_SEAT;
        let target =
            if restore.is_null() || crate::surface_rec_for_resource(&*state, restore).is_null() {
                crate::keyboard_focus_fallback(&*state, seat, panel)
            } else {
                restore
            };
        (*state).pending_keyboard_focus.insert(
            seat,
            crate::DeferredKeyboardFocus {
                target,
                restoring_from: panel,
            },
        );
    }
}

unsafe fn surface_resource(record: *mut ShellPanelRec) -> *mut ffi::wl_resource {
    unsafe {
        if (*record).surface.is_null() {
            std::ptr::null_mut()
        } else {
            (*(*record).surface).resource
        }
    }
}

/// Withdraw everything the panel holds. Shared by role-object destruction,
/// surface destruction and shell-client retirement.
unsafe fn retire(record: *mut ShellPanelRec) {
    unsafe {
        let state = (*record).state;
        release_keyboard(record);
        // A focus restoration may already be queued onto the dying surface.
        let panel = surface_resource(record);
        if !panel.is_null() {
            (*state)
                .pending_keyboard_focus
                .retain(|_, pending| pending.target != panel);
            crate::revoke_session_lock_focus(&mut *state, panel);
        }
        if !(*record).surface.is_null() {
            let surface = (*record).surface;
            (*surface).shell_panel = std::ptr::null_mut();
            (*surface).mapped = false;
            crate::schedule_pointer_rehit(state, None);
        }
        (*record).surface = std::ptr::null_mut();
        if std::ptr::eq((*state).shell_panel as *const ShellPanelRec, record) {
            (*state).shell_panel = std::ptr::null_mut();
        }
        (*record).reservation = ShellReservation::default();
        (*record).dock = None;
        (*record).immersive = false;
        (*record).minimize_targets.clear();
        (*record).live_previews.clear();
        (*state).shell_requests.clear();
        (*state).shell_revision = (*state).shell_revision.wrapping_add(1);
    }
}

unsafe extern "C" fn shell_panel_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        retire(record);
        drop(Box::from_raw(record));
        log::info!("[server] shell panel role withdrawn");
    }
}

/// Detach the role record before the `wl_surface` allocation is reclaimed.
pub(crate) unsafe fn shell_panel_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).shell_panel.is_null() {
            return;
        }
        let record = (*surface).shell_panel as *mut ShellPanelRec;
        retire(record);
    }
}

/// The panel record of the current generation, if it has a live surface.
fn live_panel(state: &State) -> Option<(&ShellPanelRec, &SurfaceRec)> {
    let record = state.shell_panel as *const ShellPanelRec;
    if record.is_null() {
        return None;
    }
    // SAFETY: `shell_panel` is cleared by `retire` before the record is freed,
    // and the record clears its surface pointer before the surface is freed.
    let record = unsafe { &*record };
    if record.surface.is_null() {
        return None;
    }
    Some((record, unsafe { &*record.surface }))
}

/// Whether the panel contributes pixels and input to the physical output.
pub(crate) fn shell_panel_presented(state: &State) -> Option<&SurfaceRec> {
    if state.shell_suppressed || state.session_lock_phase.is_active() {
        return None;
    }
    live_panel(state)
        .map(|(_, surface)| surface)
        .filter(|surface| surface.mapped)
}

pub(crate) fn is_presented_shell_panel(state: &State, surface: *const SurfaceRec) -> bool {
    shell_panel_presented(state).is_some_and(|panel| std::ptr::eq(panel, surface))
}

impl crate::Server {
    /// Attach a new shell generation and return its client endpoint
    /// (ADR-0297). A previous shell client is disconnected first, so at most
    /// one generation exists and nothing a retired generation held survives
    /// into the next. Possession of the endpoint is the only credential.
    pub fn connect_shell_client(&mut self) -> std::io::Result<std::os::unix::net::UnixStream> {
        self.disconnect_shell_client();
        let (server, client) = std::os::unix::net::UnixStream::pair()?;
        let id = crate::server::attach_client(&mut self.state, server, None)?;
        // SO_PEERCRED on a socket pair names its creator; the endpoint is
        // handed to a child, so the PID is not its identity.
        self.state.client_process_ids.remove(&id);
        let raw = self
            .state
            .clients
            .iter()
            .find_map(|(raw, candidate)| (*candidate == id).then_some(*raw))
            .ok_or_else(|| std::io::Error::other("shell client was not registered"))?;
        self.state.shell_client = raw as *mut ffi::wl_client;
        self.state.shell_generation = self.state.shell_generation.wrapping_add(1);
        self.state.shell_revision = self.state.shell_revision.wrapping_add(1);
        log::info!(
            "[server] shell generation {} attached",
            self.state.shell_generation
        );
        Ok(client)
    }

    /// Disconnect the current shell generation, destroying every object it
    /// owns. No-op without one.
    pub fn disconnect_shell_client(&mut self) {
        let client = self.state.shell_client;
        if client.is_null() {
            return;
        }
        self.state.shell_client = std::ptr::null_mut();
        // Destroying the client runs the resource destructors above, which
        // retire the panel, and the client-destroy listener.
        unsafe { ffi::wl_client_destroy(client) };
        self.state.shell_revision = self.state.shell_revision.wrapping_add(1);
        log::info!(
            "[server] shell generation {} disconnected",
            self.state.shell_generation
        );
    }

    /// Whether a shell generation is attached.
    pub fn shell_client_connected(&self) -> bool {
        !self.state.shell_client.is_null()
    }

    /// The current shell generation number; it increases with every attach.
    pub fn shell_generation(&self) -> u64 {
        self.state.shell_generation
    }

    /// Bumped whenever the panel's reservation, presence or generation
    /// changes, so the runtime can re-lay out the work area and repaint.
    pub fn shell_revision(&self) -> u64 {
        self.state.shell_revision
    }

    /// Hide the panel's pixels and input while a compositor-owned exclusive
    /// or modal presentation owns the output.
    pub fn set_shell_suppressed(&mut self, suppressed: bool) {
        if self.state.shell_suppressed == suppressed {
            return;
        }
        self.state.shell_suppressed = suppressed;
        self.state.shell_revision = self.state.shell_revision.wrapping_add(1);
        if let Some((record, _)) = live_panel(&self.state) {
            let record = record as *const ShellPanelRec as *mut ShellPanelRec;
            unsafe { sync_keyboard(record) };
        }
        unsafe { crate::schedule_pointer_rehit(self.state.as_mut(), None) };
    }

    /// Re-send the panel configure after the primary output's logical size
    /// or position changed.
    pub fn shell_outputs_changed(&mut self) {
        let record = self.state.shell_panel as *mut ShellPanelRec;
        if record.is_null() {
            return;
        }
        unsafe {
            let surface = (*record).surface;
            if !surface.is_null() {
                (*surface).position = self.state.output_geometry.logical_rect().origin;
            }
            let size = self.state.output_geometry.logical_size();
            let latest = (*record)
                .pending_configures
                .last()
                .map(|(_, size)| *size)
                .or((*record).configured);
            if latest != Some(size) {
                send_configure(record);
            }
            (*record).reservation = (*record).reservation.clamped_to(size);
        }
        self.state.shell_revision = self.state.shell_revision.wrapping_add(1);
    }

    /// Deliver a presentation command to the current shell generation.
    /// Returns whether a panel received it.
    pub fn send_shell_command(&mut self, command: &ShellCommand) -> bool {
        let record = self.state.shell_panel as *mut ShellPanelRec;
        if record.is_null() {
            log::debug!("[server] no shell panel for {command:?}");
            return false;
        }
        let resource = unsafe { (*record).resource };
        match command {
            ShellCommand::ShowOsd(osd) => {
                let (Ok(title), Ok(detail)) = (
                    CString::new(osd.title.as_str()),
                    CString::new(osd.detail.as_deref().unwrap_or_default()),
                ) else {
                    log::warn!("[server] OSD text contains NUL; not delivered");
                    return false;
                };
                unsafe {
                    ffi::wl_resource_post_event(
                        resource,
                        ffi::TESSERA_SHELL_PANEL_V1_SHOW_OSD,
                        osd.kind as u32,
                        title.as_ptr(),
                        detail.as_ptr(),
                        osd.level.map_or(-1, i32::from),
                        u32::from(osd.critical),
                    );
                }
            }
            ShellCommand::ShowGlance => unsafe {
                ffi::wl_resource_post_event(resource, ffi::TESSERA_SHELL_PANEL_V1_SHOW_GLANCE);
            },
            ShellCommand::BatteryAlert { percent, critical } => unsafe {
                ffi::wl_resource_post_event(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_BATTERY_ALERT,
                    u32::from(*percent),
                    u32::from(*critical),
                );
            },
            ShellCommand::CancelBatteryAlert => unsafe {
                ffi::wl_resource_post_event(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_BATTERY_ALERT_CANCEL,
                );
            },
            ShellCommand::Present { surface, mode } => unsafe {
                ffi::wl_resource_post_event(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_PRESENT,
                    *surface as u32,
                    *mode as u32,
                );
            },
            ShellCommand::SummonDock(slot) => unsafe {
                ffi::wl_resource_post_event(
                    resource,
                    ffi::TESSERA_SHELL_PANEL_V1_SUMMON_DOCK,
                    *slot as u32,
                );
            },
            ShellCommand::DismissModal => unsafe {
                ffi::wl_resource_post_event(resource, ffi::TESSERA_SHELL_PANEL_V1_DISMISS_MODAL);
            },
        }
        unsafe { (*record).engaged = true };
        true
    }

    /// Whether the current shell generation is answering.
    pub fn shell_liveness(&self) -> ShellLiveness {
        let Some((record, surface)) = live_panel(&self.state) else {
            return ShellLiveness::Unbound;
        };
        if record.ping.is_some() {
            return ShellLiveness::Awaiting;
        }
        let holds_input = self
            .state
            .seat_runtime(crate::HUMAN_SEAT)
            .is_some_and(|seat| {
                !surface.resource.is_null()
                    && (seat.pointer_focus == surface.resource
                        || seat.keyboard_focus == surface.resource)
            });
        if record.engaged || record.holds_keyboard || holds_input {
            ShellLiveness::Engaged
        } else {
            ShellLiveness::Idle
        }
    }

    /// Ping the current shell generation unless a ping is already
    /// unanswered. Returns whether a ping is now outstanding.
    pub fn ping_shell_client(&mut self) -> bool {
        let record = self.state.shell_panel as *mut ShellPanelRec;
        if record.is_null() {
            return false;
        }
        unsafe {
            if (*record).ping.is_none() {
                let serial = ffi::wl_display_next_serial(self.state.display);
                (*record).ping = Some(serial);
                (*record).engaged = false;
                ffi::wl_resource_post_event(
                    (*record).resource,
                    ffi::TESSERA_SHELL_PANEL_V1_PING,
                    serial,
                );
                ffi::wl_display_flush_clients(self.state.display);
            }
        }
        true
    }

    /// Committed shapes of the visible panel. Suppression and lock withdraw them.
    pub fn shell_backdrop_bodies(&self) -> &[ShellBackdropBody] {
        if shell_panel_presented(&self.state).is_none() {
            return &[];
        }
        live_panel(&self.state).map_or(&[], |(record, _)| record.backdrop_bodies.as_slice())
    }

    /// The dock facts of the current generation, once it has reported them.
    pub fn shell_dock(&self) -> Option<ShellDock> {
        live_panel(&self.state).and_then(|(record, _)| record.dock)
    }

    /// Whether an immersive shell surface owns the output. False without a
    /// presented panel.
    pub fn shell_immersive(&self) -> bool {
        shell_panel_presented(&self.state).is_some()
            && live_panel(&self.state).is_some_and(|(record, _)| record.immersive)
    }

    /// Where minimizing windows fly: the panel's committed targets, in
    /// output-local logical pixels.
    pub fn shell_minimize_targets(
        &self,
    ) -> Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)> {
        live_panel(&self.state)
            .map(|(record, _)| record.minimize_targets.clone())
            .unwrap_or_default()
    }

    /// The live previews the presented panel committed, limited to windows
    /// the physical user's seat controls. Empty while the panel is hidden.
    pub fn shell_live_previews(&self) -> Vec<ShellLivePreview> {
        if shell_panel_presented(&self.state).is_none() {
            return Vec::new();
        }
        live_panel(&self.state)
            .map(|(record, _)| {
                record
                    .live_previews
                    .iter()
                    .filter(|preview| self.human_controls_window(preview.window))
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Work-area reservation of the current panel, or zero without one.
    pub fn shell_reservation(&self) -> ShellReservation {
        live_panel(&self.state)
            .map(|(record, _)| record.reservation)
            .unwrap_or_default()
    }

    /// Take the oldest live generation request. Unexecuted requests are
    /// discarded when their generation retires.
    pub fn next_shell_request(&mut self) -> Option<ShellRequest> {
        self.state.shell_requests.pop_front()
    }

    pub fn has_shell_requests(&self) -> bool {
        !self.state.shell_requests.is_empty()
    }

    /// Whether the current generation has bound its panel and can receive
    /// presentation commands.
    pub fn shell_panel_bound(&self) -> bool {
        !self.state.shell_panel.is_null()
    }

    /// Whether the panel draws on the physical output this frame.
    pub fn shell_panel_presented(&self) -> bool {
        shell_panel_presented(&self.state).is_some()
    }

    /// Resource id of the presented panel surface.
    pub fn shell_panel_surface_id(&self) -> Option<usize> {
        shell_panel_presented(&self.state).map(|surface| surface.resource as usize)
    }

    /// The panel's shm pixels, when presented with shm content.
    pub fn shell_panel_frames(&self) -> Vec<crate::SurfacePixels<'_>> {
        shell_panel_presented(&self.state)
            .filter(|surface| !surface.content_is_dmabuf && !surface.pixels.is_empty())
            .map(|surface| {
                let mut frame = crate::server::surface_pixels_at(surface, surface.position);
                self.place_panel_buffer(surface, &mut frame.geometry);
                frame
            })
            .into_iter()
            .collect()
    }

    /// The panel's dma-buf, when presented with dma-buf content.
    pub fn shell_panel_dmabuf_frames(&self) -> Vec<crate::SurfaceDmabuf> {
        shell_panel_presented(&self.state)
            .filter(|surface| surface.content_is_dmabuf)
            .and_then(|surface| {
                let mut frame = crate::server::surface_dmabuf_at(surface, surface.position)?;
                self.place_panel_buffer(surface, &mut frame.geometry);
                Some(frame)
            })
            .into_iter()
            .collect()
    }

    fn place_panel_buffer(
        &self,
        surface: &SurfaceRec,
        geometry: &mut tessera_primitives::SurfaceGeometry,
    ) {
        geometry.output_clip = self.panel_paint_clip(surface);
        // Retirement clears the role pointer synchronously. Geometry follows
        // the readable buffer even when a differently sized one is staged.
        let panel = unsafe { (surface.shell_panel as *const ShellPanelRec).as_ref() };
        if let Some(rect) = panel.and_then(|r| r.buffer_rect.visible) {
            geometry.position.x = geometry.position.x.saturating_add(rect.origin.x);
            geometry.position.y = geometry.position.y.saturating_add(rect.origin.y);
            geometry.viewport_dst = Some(rect.size);
        }
    }

    pub(crate) fn panel_input_extent(
        &self,
        surface: &SurfaceRec,
    ) -> Option<tessera_primitives::Size> {
        let panel = unsafe { (surface.shell_panel as *const ShellPanelRec).as_ref()? };
        panel
            .buffer_rect
            .visible
            .map(|_| self.state.output_geometry.logical_size())
    }

    fn panel_paint_clip(&self, surface: &SurfaceRec) -> Option<tessera_primitives::Rect> {
        // SAFETY: role destruction clears the surface's pointer synchronously.
        let panel = unsafe { (surface.shell_panel as *const ShellPanelRec).as_ref()? };
        let rect = panel.paint_bounds.visible?;
        let size = self.state.output_geometry.logical_size();
        let x0 = rect.origin.x.clamp(0, size.w.max(0));
        let y0 = rect.origin.y.clamp(0, size.h.max(0));
        let x1 = rect
            .origin
            .x
            .saturating_add(rect.size.w)
            .clamp(0, size.w.max(0));
        let y1 = rect
            .origin
            .y
            .saturating_add(rect.size.h)
            .clamp(0, size.h.max(0));
        Some(tessera_primitives::Rect::new(
            surface.position.x.saturating_add(x0),
            surface.position.y.saturating_add(y0),
            x1 - x0,
            y1 - y0,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_arrays_reject_nonfinite_invalid_and_oversized_records() {
        let record = |values: [f32; 6]| {
            values
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let valid = record([0.0, -4.0, 48.0, 37.0, 6.0, 0.9]);
        assert_eq!(parse_backdrop_bodies(&valid).unwrap().len(), 1);
        assert!(parse_backdrop_bodies(&valid[..23]).is_none());
        assert!(parse_backdrop_bodies(&valid.repeat(33)).is_none());
        assert!(parse_backdrop_bodies(&record([f32::NAN, 0.0, 1.0, 1.0, 0.0, 1.0])).is_none());
        assert!(parse_backdrop_bodies(&record([0.0, 0.0, -1.0, 1.0, 0.0, 1.0])).is_none());
    }

    fn minimize_record(window: u64, rect: [i32; 4]) -> Vec<u8> {
        let mut bytes = window.to_le_bytes().to_vec();
        for value in rect {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn minimize_target_records_parse_and_bounds_are_enforced() {
        let bytes = [
            minimize_record(7, [1, 2, 3, 4]),
            minimize_record(9, [5, 6, 7, 8]),
        ]
        .concat();
        assert_eq!(
            parse_minimize_targets(&bytes),
            Some(vec![
                (
                    tessera_desktop::window::WindowId(7),
                    tessera_primitives::Rect::new(1, 2, 3, 4)
                ),
                (
                    tessera_desktop::window::WindowId(9),
                    tessera_primitives::Rect::new(5, 6, 7, 8)
                ),
            ])
        );
        assert_eq!(parse_minimize_targets(&[]), Some(Vec::new()));
        assert!(parse_minimize_targets(&bytes[..5]).is_none());
        assert!(parse_minimize_targets(&minimize_record(1, [0, 0, -1, 4])).is_none());
        let flood = minimize_record(1, [0, 0, 1, 1]).repeat(MAX_MINIMIZE_TARGETS + 1);
        assert!(parse_minimize_targets(&flood).is_none());
    }

    #[test]
    fn live_preview_records_clamp_and_refuse_non_finite_values() {
        let mut bytes = minimize_record(3, [10, 20, 30, 40]);
        for value in [12.0f32, 2.0, -1.0] {
            bytes.extend(value.to_le_bytes());
        }
        let previews = parse_live_previews(&bytes).unwrap();
        assert_eq!(previews[0].opacity, 1.0);
        assert_eq!(previews[0].brightness, 0.0);
        assert_eq!(
            previews[0].rect,
            tessera_primitives::Rect::new(10, 20, 30, 40)
        );
        let mut nan = minimize_record(3, [0, 0, 1, 1]);
        for value in [0.0f32, f32::NAN, 1.0] {
            nan.extend(value.to_le_bytes());
        }
        assert!(parse_live_previews(&nan).is_none());
    }
}
