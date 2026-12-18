//! Raw FFI to libwayland-server. The unsafe seam; safe orchestration lives in
//! the parent module.
//
// This module mirrors the complete libwayland-server ABI surface (opcodes,
// interface tables, extern fns, core ABI types). Not every symbol is wired
// into a caller yet — they are kept complete so wiring the next server-side
// request is local. The broad allows below reflect that this is a binding
// module, not application code.
#![allow(
    non_camel_case_types,
    non_upper_case_globals,
    dead_code,
    unused_imports
)]

use std::os::raw::{c_char, c_int, c_uint, c_void};

// Canonical protocol ABI types and the xdg-shell interface tables come from the
// shared protocols crate.
pub use tessera_wayland_protocols::{wl_array, wl_interface, wl_message};
pub use tessera_wayland_protocols::{wp_viewport_interface, wp_viewporter_interface};
pub use tessera_wayland_protocols::{
    xdg_popup_interface, xdg_positioner_interface, xdg_surface_interface, xdg_toplevel_interface,
    xdg_wm_base_interface,
};
pub use tessera_wayland_protocols::{
    zwp_linux_buffer_params_v1_interface, zwp_linux_dmabuf_feedback_v1_interface,
    zwp_linux_dmabuf_v1_interface,
};
pub use tessera_wayland_protocols::{
    zwp_tablet_manager_v2_interface, zwp_tablet_pad_group_v2_interface,
    zwp_tablet_pad_ring_v2_interface, zwp_tablet_pad_strip_v2_interface,
    zwp_tablet_pad_v2_interface, zwp_tablet_seat_v2_interface, zwp_tablet_tool_v2_interface,
    zwp_tablet_v2_interface,
};

// ----- extension protocol interface tables -----
pub use tessera_wayland_protocols::{
    ext_data_control_device_v1_interface, ext_data_control_manager_v1_interface,
    ext_data_control_offer_v1_interface, ext_data_control_source_v1_interface,
    ext_foreign_toplevel_handle_v1_interface, ext_foreign_toplevel_list_v1_interface,
    ext_idle_notification_v1_interface, ext_idle_notifier_v1_interface,
    ext_session_lock_manager_v1_interface, ext_session_lock_surface_v1_interface,
    ext_session_lock_v1_interface, wp_color_management_output_v1_interface,
    wp_color_management_surface_feedback_v1_interface, wp_color_management_surface_v1_interface,
    wp_color_manager_v1_interface, wp_content_type_manager_v1_interface,
    wp_content_type_v1_interface, wp_cursor_shape_device_v1_interface,
    wp_cursor_shape_manager_v1_interface, wp_fractional_scale_manager_v1_interface,
    wp_fractional_scale_v1_interface, wp_image_description_creator_icc_v1_interface,
    wp_image_description_creator_params_v1_interface, wp_image_description_info_v1_interface,
    wp_image_description_reference_v1_interface, wp_image_description_v1_interface,
    wp_presentation_feedback_interface, wp_presentation_interface,
    wp_tearing_control_manager_v1_interface, wp_tearing_control_v1_interface,
    xdg_activation_token_v1_interface, xdg_activation_v1_interface,
    xdg_toplevel_drag_manager_v1_interface, xdg_toplevel_drag_v1_interface,
    zwp_confined_pointer_v1_interface, zwp_idle_inhibit_manager_v1_interface,
    zwp_idle_inhibitor_v1_interface, zwp_input_method_keyboard_grab_v2_interface,
    zwp_input_method_manager_v2_interface, zwp_input_method_v2_interface,
    zwp_input_popup_surface_v2_interface, zwp_keyboard_shortcuts_inhibit_manager_v1_interface,
    zwp_keyboard_shortcuts_inhibitor_v1_interface, zwp_locked_pointer_v1_interface,
    zwp_pointer_constraints_v1_interface, zwp_pointer_gesture_hold_v1_interface,
    zwp_pointer_gesture_pinch_v1_interface, zwp_pointer_gesture_swipe_v1_interface,
    zwp_pointer_gestures_v1_interface, zwp_relative_pointer_manager_v1_interface,
    zwp_relative_pointer_v1_interface, zwp_text_input_manager_v3_interface,
    zwp_text_input_v3_interface, zwp_virtual_keyboard_manager_v1_interface,
    zwp_virtual_keyboard_v1_interface, zxdg_decoration_manager_v1_interface,
    zxdg_exported_v2_interface, zxdg_exporter_v2_interface, zxdg_imported_v2_interface,
    zxdg_importer_v2_interface, zxdg_output_manager_v1_interface, zxdg_output_v1_interface,
    zxdg_toplevel_decoration_v1_interface,
};
pub use tessera_wayland_protocols::{
    tessera_shell_panel_v1_interface, tessera_shell_v1_interface,
    wp_alpha_modifier_surface_v1_interface, wp_alpha_modifier_v1_interface,
    wp_color_representation_manager_v1_interface, wp_color_representation_surface_v1_interface,
    wp_commit_timer_v1_interface, wp_commit_timing_manager_v1_interface,
    wp_fifo_manager_v1_interface, wp_fifo_v1_interface, wp_linux_drm_syncobj_manager_v1_interface,
    wp_linux_drm_syncobj_surface_v1_interface, wp_linux_drm_syncobj_timeline_v1_interface,
    wp_pointer_warp_v1_interface, wp_security_context_manager_v1_interface,
    wp_security_context_v1_interface, wp_single_pixel_buffer_manager_v1_interface,
    xdg_dialog_v1_interface, xdg_toplevel_icon_manager_v1_interface,
    xdg_toplevel_icon_v1_interface, xdg_toplevel_tag_manager_v1_interface,
    xdg_wm_dialog_v1_interface,
};

pub type wl_display = c_void;
pub type wl_client = c_void;
pub type wl_resource = c_void;
pub type wl_global = c_void;
pub type wl_event_loop = c_void;
pub type wl_shm_buffer = c_void;

#[repr(C)]
pub struct wl_list {
    pub prev: *mut wl_list,
    pub next: *mut wl_list,
}

pub type wl_notify_func_t =
    Option<unsafe extern "C" fn(listener: *mut wl_listener, data: *mut c_void)>;

#[repr(C)]
pub struct wl_listener {
    pub link: wl_list,
    pub notify: wl_notify_func_t,
}

/// Global bind callback: `void (*)(wl_client*, void *data, uint32_t version, uint32_t id)`.
pub type wl_global_bind_func = unsafe extern "C" fn(*mut wl_client, *mut c_void, u32, u32);
pub type wl_display_global_filter_func = Option<
    unsafe extern "C" fn(
        client: *const wl_client,
        global: *const wl_global,
        data: *mut c_void,
    ) -> bool,
>;

/// Resource destroy callback: `void (*)(wl_resource*)`.
pub type wl_resource_destroy_func = unsafe extern "C" fn(*mut wl_resource);

// Event opcodes for the events the server sends.
pub const WL_OUTPUT_GEOMETRY: u32 = 0;
pub const WL_OUTPUT_MODE: u32 = 1;
pub const WL_OUTPUT_DONE: u32 = 2;
pub const WL_OUTPUT_SCALE: u32 = 3;
pub const WL_OUTPUT_NAME: u32 = 4;
pub const WL_OUTPUT_DESCRIPTION: u32 = 5;
pub const WL_OUTPUT_MODE_CURRENT: u32 = 0x1;
pub const WL_SURFACE_ENTER: u32 = 0;
pub const WL_SURFACE_LEAVE: u32 = 1;
pub const WL_SURFACE_PREFERRED_BUFFER_SCALE: u32 = 2;
pub const WL_SURFACE_PREFERRED_BUFFER_TRANSFORM: u32 = 3;
pub const WL_SURFACE_ERROR_INVALID_OFFSET: u32 = 3;
pub const WL_SURFACE_ERROR_NO_BUFFER: u32 = 5;
pub const WL_CALLBACK_DONE: u32 = 0;
pub const WL_BUFFER_RELEASE: u32 = 0;

/// `wl_data_device` event opcodes.
pub const WL_DATA_DEVICE_DATA_OFFER: u32 = 0;
pub const WL_DATA_DEVICE_ENTER: u32 = 1;
pub const WL_DATA_DEVICE_LEAVE: u32 = 2;
pub const WL_DATA_DEVICE_MOTION: u32 = 3;
pub const WL_DATA_DEVICE_DROP: u32 = 4;
pub const WL_DATA_DEVICE_SELECTION: u32 = 5;
/// `wl_data_offer` event opcodes.
pub const WL_DATA_OFFER_OFFER: u32 = 0;
pub const WL_DATA_OFFER_SOURCE_ACTIONS: u32 = 1;
pub const WL_DATA_OFFER_ACTION: u32 = 2;
/// `wl_data_source` event opcodes.
pub const WL_DATA_SOURCE_TARGET: u32 = 0;
pub const WL_DATA_SOURCE_SEND: u32 = 1;
pub const WL_DATA_SOURCE_CANCELLED: u32 = 2;
pub const WL_DATA_SOURCE_DND_DROP_PERFORMED: u32 = 3;
pub const WL_DATA_SOURCE_DND_FINISHED: u32 = 4;
pub const WL_DATA_SOURCE_ACTION: u32 = 5;
pub const WL_DATA_ACTION_NONE: u32 = 0;
pub const WL_DATA_ACTION_COPY: u32 = 1;
pub const WL_DATA_ACTION_MOVE: u32 = 2;
pub const WL_DATA_ACTION_ASK: u32 = 4;
pub const WL_DATA_ACTION_MASK: u32 = 7;
pub const WL_DATA_SOURCE_ERROR_INVALID_ACTION_MASK: u32 = 0;
pub const WL_DATA_SOURCE_ERROR_INVALID_SOURCE: u32 = 1;
pub const WL_DATA_OFFER_ERROR_INVALID_FINISH: u32 = 0;
pub const WL_DATA_OFFER_ERROR_INVALID_ACTION_MASK: u32 = 1;
pub const WL_DATA_OFFER_ERROR_INVALID_ACTION: u32 = 2;
pub const WL_DATA_OFFER_ERROR_INVALID_OFFER: u32 = 3;
pub const XDG_SURFACE_CONFIGURE: u32 = 0;
pub const XDG_TOPLEVEL_CONFIGURE: u32 = 0;
pub const XDG_TOPLEVEL_CLOSE: u32 = 1;
pub const XDG_TOPLEVEL_CONFIGURE_BOUNDS: u32 = 2;
pub const XDG_TOPLEVEL_WM_CAPABILITIES: u32 = 3;
pub const XDG_TOPLEVEL_STATE_TILED_LEFT: u32 = 5;
pub const XDG_TOPLEVEL_STATE_TILED_RIGHT: u32 = 6;
pub const XDG_TOPLEVEL_STATE_TILED_TOP: u32 = 7;
pub const XDG_TOPLEVEL_STATE_TILED_BOTTOM: u32 = 8;
pub const XDG_TOPLEVEL_STATE_SUSPENDED: u32 = 9;
pub const XDG_TOPLEVEL_WM_CAPABILITIES_WINDOW_MENU: u32 = 1;
pub const XDG_TOPLEVEL_WM_CAPABILITIES_MAXIMIZE: u32 = 2;
pub const XDG_TOPLEVEL_WM_CAPABILITIES_FULLSCREEN: u32 = 3;
pub const XDG_TOPLEVEL_WM_CAPABILITIES_MINIMIZE: u32 = 4;
pub const XDG_WM_BASE_PING: u32 = 0;
/// `xdg_popup` event opcodes.
pub const XDG_POPUP_CONFIGURE: u32 = 0;
pub const XDG_POPUP_POPUP_DONE: u32 = 1;
pub const XDG_POPUP_REPOSITIONED: u32 = 2;

/// `zxdg_output_v1` event opcodes.
/// `logical_position`/`logical_size`/`name`/`description` are sent on first
/// bind and whenever the output's logical extents change. `done` exists since
/// v1 and is deprecated in v3, where a paired `wl_output.done` ends the batch.
pub const ZXDG_OUTPUT_V1_LOGICAL_POSITION: u32 = 0;
pub const ZXDG_OUTPUT_V1_LOGICAL_SIZE: u32 = 1;
pub const ZXDG_OUTPUT_V1_DONE: u32 = 2;
pub const ZXDG_OUTPUT_V1_NAME: u32 = 3;
pub const ZXDG_OUTPUT_V1_DESCRIPTION: u32 = 4;
pub const ZXDG_TOPLEVEL_DECORATION_V1_CONFIGURE: u32 = 0;
pub const ZXDG_TOPLEVEL_DECORATION_V1_MODE_CLIENT_SIDE: u32 = 1;
pub const ZXDG_TOPLEVEL_DECORATION_V1_MODE_SERVER_SIDE: u32 = 2;
pub const ZXDG_TOPLEVEL_DECORATION_V1_ERROR_ALREADY_CONSTRUCTED: u32 = 1;
pub const ZXDG_TOPLEVEL_DECORATION_V1_ERROR_ORPHANED: u32 = 2;
pub const ZXDG_TOPLEVEL_DECORATION_V1_ERROR_INVALID_MODE: u32 = 3;
pub const XDG_ACTIVATION_TOKEN_V1_DONE: u32 = 0;
pub const XDG_ACTIVATION_TOKEN_V1_ERROR_ALREADY_USED: u32 = 0;
pub const WL_SEAT_CAPABILITIES: u32 = 0;
pub const WL_SEAT_NAME: u32 = 1;
/// `wl_seat.capability.pointer` bit.
pub const WL_SEAT_CAPABILITY_POINTER: u32 = 1;
/// `wl_seat.capability.keyboard` bit.
pub const WL_SEAT_CAPABILITY_KEYBOARD: u32 = 2;
/// `wl_seat.capability.touch` bit.
pub const WL_SEAT_CAPABILITY_TOUCH: u32 = 4;

/// `wl_pointer` event opcodes.
pub const WL_POINTER_ENTER: u32 = 0;
pub const WL_POINTER_LEAVE: u32 = 1;
pub const WL_POINTER_MOTION: u32 = 2;
pub const WL_POINTER_BUTTON: u32 = 3;
pub const WL_POINTER_AXIS: u32 = 4;
/// `wl_pointer.frame` (v5+).
pub const WL_POINTER_FRAME: u32 = 5;
/// `wl_pointer.axis_source` (v5+).
pub const WL_POINTER_AXIS_SOURCE: u32 = 6;
/// `wl_pointer.axis_stop` (v5+).
pub const WL_POINTER_AXIS_STOP: u32 = 7;
/// `wl_pointer.axis_discrete` (v5+).
pub const WL_POINTER_AXIS_DISCRETE: u32 = 8;
/// `wl_pointer.axis_value120` (v8+).
pub const WL_POINTER_AXIS_VALUE120: u32 = 9;
/// `wl_pointer.axis_relative_direction` (v9+).
pub const WL_POINTER_AXIS_RELATIVE_DIRECTION: u32 = 10;

/// `wl_pointer.axis` axis enum values.
pub const WL_POINTER_AXIS_VERTICAL_SCROLL: u32 = 0;
pub const WL_POINTER_AXIS_HORIZONTAL_SCROLL: u32 = 1;
/// `wl_pointer.axis_source` enum values.
pub const WL_POINTER_AXIS_SOURCE_WHEEL: u32 = 0;
pub const WL_POINTER_AXIS_SOURCE_FINGER: u32 = 1;
pub const WL_POINTER_AXIS_SOURCE_CONTINUOUS: u32 = 2;
pub const WL_POINTER_AXIS_SOURCE_WHEEL_TILT: u32 = 3;
/// `wl_pointer.axis_relative_direction` enum values.
pub const WL_POINTER_AXIS_RELATIVE_DIRECTION_IDENTICAL: u32 = 0;
pub const WL_POINTER_AXIS_RELATIVE_DIRECTION_INVERTED: u32 = 1;

/// `wl_keyboard` event opcodes.
pub const WL_KEYBOARD_KEYMAP: u32 = 0;
pub const WL_KEYBOARD_ENTER: u32 = 1;
pub const WL_KEYBOARD_LEAVE: u32 = 2;
pub const WL_KEYBOARD_KEY: u32 = 3;
pub const WL_KEYBOARD_MODIFIERS: u32 = 4;
pub const WL_KEYBOARD_REPEAT_INFO: u32 = 5;

/// `wl_touch` event opcodes.
pub const WL_TOUCH_DOWN: u32 = 0;
pub const WL_TOUCH_UP: u32 = 1;
pub const WL_TOUCH_MOTION: u32 = 2;
pub const WL_TOUCH_FRAME: u32 = 3;
pub const WL_TOUCH_CANCEL: u32 = 4;
pub const WL_TOUCH_SHAPE: u32 = 5;
pub const WL_TOUCH_ORIENTATION: u32 = 6;

/// `wl_keyboard.keymap.format`: 0 = no keymap, 1 = xkb string in fd.
pub const WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1: u32 = 1;

// ----- extension protocol event opcodes -----

// zxdg_output_v1 opcodes (ZXDG_OUTPUT_V1_*) are declared above near the
// output section; reused by the extensions module.

// wp_fractional_scale_v1
pub const WP_FRACTIONAL_SCALE_V1_PREFERRED_SCALE: u32 = 0;

// wp_tearing_control_manager_v1 error
pub const WP_TEARING_CONTROL_MANAGER_V1_ERROR_TEARING_CONTROL_EXISTS: u32 = 0;

// wp_content_type_manager_v1 error
pub const WP_CONTENT_TYPE_MANAGER_V1_ERROR_ALREADY_CONSTRUCTED: u32 = 0;

// wl_display error used for a request argument outside its protocol enum.
pub const WL_DISPLAY_ERROR_INVALID_METHOD: u32 = 1;

// wp_tearing_control_v1 presentation_hint enum
pub const WP_TEARING_CONTROL_V1_PRESENTATION_HINT_VSYNC: u32 = 0;
pub const WP_TEARING_CONTROL_V1_PRESENTATION_HINT_ASYNC: u32 = 1;

// zwp_relative_pointer_v1
pub const ZWP_RELATIVE_POINTER_V1_RELATIVE_MOTION: u32 = 0;

// zwp_pointer_gesture_{swipe,pinch,hold}_v1
pub const ZWP_POINTER_GESTURE_SWIPE_V1_BEGIN: u32 = 0;
pub const ZWP_POINTER_GESTURE_SWIPE_V1_UPDATE: u32 = 1;
pub const ZWP_POINTER_GESTURE_SWIPE_V1_END: u32 = 2;
pub const ZWP_POINTER_GESTURE_PINCH_V1_BEGIN: u32 = 0;
pub const ZWP_POINTER_GESTURE_PINCH_V1_UPDATE: u32 = 1;
pub const ZWP_POINTER_GESTURE_PINCH_V1_END: u32 = 2;
pub const ZWP_POINTER_GESTURE_HOLD_V1_BEGIN: u32 = 0;
pub const ZWP_POINTER_GESTURE_HOLD_V1_END: u32 = 1;

// keyboard-shortcuts-inhibit-unstable-v1
pub const ZWP_KEYBOARD_SHORTCUTS_INHIBITOR_V1_ACTIVE: u32 = 0;
pub const ZWP_KEYBOARD_SHORTCUTS_INHIBITOR_V1_INACTIVE: u32 = 1;
pub const ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_ERROR_ALREADY_INHIBITED: u32 = 0;

// zwp_confined_pointer_v1
pub const ZWP_CONFINED_POINTER_V1_CONFINED: u32 = 0;
pub const ZWP_CONFINED_POINTER_V1_UNCONFINED: u32 = 1;

// zwp_locked_pointer_v1
pub const ZWP_LOCKED_POINTER_V1_LOCKED: u32 = 0;
pub const ZWP_LOCKED_POINTER_V1_UNLOCKED: u32 = 1;

// ext_session_lock_v1
pub const EXT_SESSION_LOCK_V1_LOCKED: u32 = 0;
pub const EXT_SESSION_LOCK_V1_FINISHED: u32 = 1;
// ext_session_lock_surface_v1
pub const EXT_SESSION_LOCK_SURFACE_V1_CONFIGURE: u32 = 0;

// tessera_shell_v1 (private, ADR-0297)
pub const TESSERA_SHELL_V1_ERROR_ROLE: u32 = 0;
pub const TESSERA_SHELL_V1_ERROR_ALREADY_CONSTRUCTED: u32 = 1;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_RESERVATION: u32 = 0;
pub const TESSERA_SHELL_PANEL_V1_ERROR_UNCONFIGURED_BUFFER: u32 = 1;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_SERIAL: u32 = 2;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_KEYBOARD_INTERACTIVITY: u32 = 3;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_SESSION_ACTION: u32 = 4;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_BUILTIN: u32 = 5;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_ARRAY: u32 = 6;
pub const TESSERA_SHELL_PANEL_V1_ERROR_INVALID_EDGE: u32 = 7;
pub const TESSERA_SHELL_PANEL_V1_KEYBOARD_INTERACTIVITY_NONE: u32 = 0;
pub const TESSERA_SHELL_PANEL_V1_KEYBOARD_INTERACTIVITY_EXCLUSIVE: u32 = 1;
pub const TESSERA_SHELL_PANEL_V1_CONFIGURE: u32 = 0;
pub const TESSERA_SHELL_PANEL_V1_CLOSED: u32 = 1;
pub const TESSERA_SHELL_PANEL_V1_SHOW_OSD: u32 = 2;
/// Retired in version 5 and never sent; the opcode stays reserved so the
/// events after it keep theirs.
pub const TESSERA_SHELL_PANEL_V1_SHOW_SKYLIGHT: u32 = 3;
pub const TESSERA_SHELL_PANEL_V1_BATTERY_ALERT: u32 = 4;
pub const TESSERA_SHELL_PANEL_V1_BATTERY_ALERT_CANCEL: u32 = 5;
pub const TESSERA_SHELL_PANEL_V1_PRESENT: u32 = 6;
pub const TESSERA_SHELL_PANEL_V1_SUMMON_DOCK: u32 = 7;
pub const TESSERA_SHELL_PANEL_V1_DISMISS_MODAL: u32 = 8;
pub const TESSERA_SHELL_PANEL_V1_PING: u32 = 9;

// ext_idle_notification_v1
pub const EXT_IDLE_NOTIFICATION_V1_IDLED: u32 = 0;
pub const EXT_IDLE_NOTIFICATION_V1_RESUMED: u32 = 1;

// ext_foreign_toplevel_list_v1
pub const EXT_FOREIGN_TOPLEVEL_LIST_V1_TOPLEVEL: u32 = 0;
pub const EXT_FOREIGN_TOPLEVEL_LIST_V1_FINISHED: u32 = 1;
// ext_foreign_toplevel_handle_v1
pub const EXT_FOREIGN_TOPLEVEL_HANDLE_V1_CLOSED: u32 = 0;
pub const EXT_FOREIGN_TOPLEVEL_HANDLE_V1_DONE: u32 = 1;
pub const EXT_FOREIGN_TOPLEVEL_HANDLE_V1_TITLE: u32 = 2;
pub const EXT_FOREIGN_TOPLEVEL_HANDLE_V1_APP_ID: u32 = 3;
pub const EXT_FOREIGN_TOPLEVEL_HANDLE_V1_IDENTIFIER: u32 = 4;

// ext_data_control_device_v1 event opcodes: data_offer, selection, finished,
// primary_selection.
pub const EXT_DATA_CONTROL_DEVICE_V1_DATA_OFFER: u32 = 0;
pub const EXT_DATA_CONTROL_DEVICE_V1_SELECTION: u32 = 1;
pub const EXT_DATA_CONTROL_DEVICE_V1_FINISHED: u32 = 2;
pub const EXT_DATA_CONTROL_DEVICE_V1_PRIMARY_SELECTION: u32 = 3;
pub const EXT_DATA_CONTROL_DEVICE_V1_ERROR_USED_SOURCE: u32 = 1;
// ext_data_control_source_v1
pub const EXT_DATA_CONTROL_SOURCE_V1_SEND: u32 = 0;
pub const EXT_DATA_CONTROL_SOURCE_V1_CANCELLED: u32 = 1;
pub const EXT_DATA_CONTROL_SOURCE_V1_ERROR_INVALID_OFFER: u32 = 1;
// ext_data_control_offer_v1
pub const EXT_DATA_CONTROL_OFFER_V1_OFFER: u32 = 0;

// xdg-foreign-unstable-v2
pub const ZXDG_EXPORTER_V2_ERROR_INVALID_SURFACE: u32 = 0;
pub const ZXDG_EXPORTED_V2_HANDLE: u32 = 0;
pub const ZXDG_IMPORTED_V2_ERROR_INVALID_SURFACE: u32 = 0;
pub const ZXDG_IMPORTED_V2_DESTROYED: u32 = 0;

// wp_presentation_feedback
pub const WP_PRESENTATION_FEEDBACK_SYNC_OUTPUT: u32 = 0;
pub const WP_PRESENTATION_FEEDBACK_PRESENTED: u32 = 1;
pub const WP_PRESENTATION_FEEDBACK_DISCARDED: u32 = 2;

// zwp_text_input_v3
pub const ZWP_TEXT_INPUT_V3_ENTER: u32 = 0;
pub const ZWP_TEXT_INPUT_V3_LEAVE: u32 = 1;
pub const ZWP_TEXT_INPUT_V3_PREEDIT_STRING: u32 = 2;
pub const ZWP_TEXT_INPUT_V3_COMMIT_STRING: u32 = 3;
pub const ZWP_TEXT_INPUT_V3_DELETE_SURROUNDING_TEXT: u32 = 4;
pub const ZWP_TEXT_INPUT_V3_DONE: u32 = 5;

// input-method-unstable-v2
pub const ZWP_INPUT_METHOD_V2_ACTIVATE: u32 = 0;
pub const ZWP_INPUT_METHOD_V2_DEACTIVATE: u32 = 1;
pub const ZWP_INPUT_METHOD_V2_SURROUNDING_TEXT: u32 = 2;
pub const ZWP_INPUT_METHOD_V2_TEXT_CHANGE_CAUSE: u32 = 3;
pub const ZWP_INPUT_METHOD_V2_CONTENT_TYPE: u32 = 4;
pub const ZWP_INPUT_METHOD_V2_DONE: u32 = 5;
pub const ZWP_INPUT_METHOD_V2_UNAVAILABLE: u32 = 6;
pub const ZWP_INPUT_METHOD_V2_ERROR_ROLE: u32 = 0;
pub const ZWP_INPUT_POPUP_SURFACE_V2_TEXT_INPUT_RECTANGLE: u32 = 0;
pub const ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_KEYMAP: u32 = 0;
pub const ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_KEY: u32 = 1;
pub const ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_MODIFIERS: u32 = 2;
pub const ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_REPEAT_INFO: u32 = 3;

// virtual-keyboard-unstable-v1
pub const ZWP_VIRTUAL_KEYBOARD_V1_ERROR_NO_KEYMAP: u32 = 0;

// color-management-v1 (staging). wp_color_manager_v1 event opcodes.
pub const WP_COLOR_MANAGER_V1_SUPPORTED_INTENT: u32 = 0;
pub const WP_COLOR_MANAGER_V1_SUPPORTED_FEATURE: u32 = 1;
pub const WP_COLOR_MANAGER_V1_SUPPORTED_TF_NAMED: u32 = 2;
pub const WP_COLOR_MANAGER_V1_SUPPORTED_PRIMARIES_NAMED: u32 = 3;
pub const WP_COLOR_MANAGER_V1_DONE: u32 = 4;

// wp_color_management_output_v1 event opcodes.
pub const WP_COLOR_MANAGEMENT_OUTPUT_V1_IMAGE_DESCRIPTION_CHANGED: u32 = 0;

// wp_color_management_surface_feedback_v1 event opcodes. `preferred_changed2`
// (since 2) replaces `preferred_changed`, widening the identity to 64 bits.
pub const WP_COLOR_MANAGEMENT_SURFACE_FEEDBACK_V1_PREFERRED_CHANGED: u32 = 0;
pub const WP_COLOR_MANAGEMENT_SURFACE_FEEDBACK_V1_PREFERRED_CHANGED2: u32 = 1;

// wp_image_description_v1 event opcodes. `ready2` (since 2) replaces `ready`,
// widening the identity to 64 bits.
pub const WP_IMAGE_DESCRIPTION_V1_FAILED: u32 = 0;
pub const WP_IMAGE_DESCRIPTION_V1_READY: u32 = 1;
pub const WP_IMAGE_DESCRIPTION_V1_READY2: u32 = 2;

pub const WP_COLOR_REPRESENTATION_MANAGER_V1_SUPPORTED_ALPHA_MODE: u32 = 0;
pub const WP_COLOR_REPRESENTATION_MANAGER_V1_SUPPORTED_COEFFICIENTS_AND_RANGES: u32 = 1;
pub const WP_COLOR_REPRESENTATION_MANAGER_V1_DONE: u32 = 2;

// wp_image_description_info_v1 event opcodes. `done` destroys the object.
pub const WP_IMAGE_DESCRIPTION_INFO_V1_DONE: u32 = 0;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_ICC_FILE: u32 = 1;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_PRIMARIES: u32 = 2;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_PRIMARIES_NAMED: u32 = 3;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_TF_POWER: u32 = 4;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_TF_NAMED: u32 = 5;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_LUMINANCES: u32 = 6;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_TARGET_PRIMARIES: u32 = 7;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_TARGET_LUMINANCE: u32 = 8;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_TARGET_MAX_CLL: u32 = 9;
pub const WP_IMAGE_DESCRIPTION_INFO_V1_TARGET_MAX_FALL: u32 = 10;

/// Convert a compositor-space `f32` to a `wl_fixed_t` (24.8) for event posting.
pub fn wl_fixed_from_f32(v: f32) -> i32 {
    (v * 256.0).round() as i32
}
pub const ZWP_LINUX_DMABUF_V1_FORMAT: u32 = 0;
pub const ZWP_LINUX_DMABUF_V1_MODIFIER: u32 = 1;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_DONE: u32 = 0;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_FORMAT_TABLE: u32 = 1;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_MAIN_DEVICE: u32 = 2;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_DONE: u32 = 3;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_TARGET_DEVICE: u32 = 4;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FORMATS: u32 = 5;
pub const ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS: u32 = 6;
pub const ZWP_LINUX_BUFFER_PARAMS_V1_CREATED: u32 = 0;
pub const ZWP_LINUX_BUFFER_PARAMS_V1_FAILED: u32 = 1;
/// `zwp_linux_buffer_params_v1.error.invalid_wl_buffer` (protocol enum value 7):
/// fatal for `create_immed` when the params object cannot yield a valid buffer.
pub const ZWP_LINUX_BUFFER_PARAMS_V1_ERROR_INVALID_WL_BUFFER: u32 = 7;

pub const ZWP_TABLET_SEAT_V2_TABLET_ADDED: u32 = 0;
pub const ZWP_TABLET_SEAT_V2_TOOL_ADDED: u32 = 1;
pub const ZWP_TABLET_V2_NAME: u32 = 0;
pub const ZWP_TABLET_V2_ID: u32 = 1;
pub const ZWP_TABLET_V2_DONE: u32 = 3;
pub const ZWP_TABLET_TOOL_V2_TYPE: u32 = 0;
pub const ZWP_TABLET_TOOL_V2_HARDWARE_SERIAL: u32 = 1;
pub const ZWP_TABLET_TOOL_V2_HARDWARE_ID_WACOM: u32 = 2;
pub const ZWP_TABLET_TOOL_V2_CAPABILITY: u32 = 3;
pub const ZWP_TABLET_TOOL_V2_DONE: u32 = 4;
pub const ZWP_TABLET_TOOL_V2_PROXIMITY_IN: u32 = 6;
pub const ZWP_TABLET_TOOL_V2_PROXIMITY_OUT: u32 = 7;
pub const ZWP_TABLET_TOOL_V2_DOWN: u32 = 8;
pub const ZWP_TABLET_TOOL_V2_UP: u32 = 9;
pub const ZWP_TABLET_TOOL_V2_MOTION: u32 = 10;
pub const ZWP_TABLET_TOOL_V2_PRESSURE: u32 = 11;
pub const ZWP_TABLET_TOOL_V2_DISTANCE: u32 = 12;
pub const ZWP_TABLET_TOOL_V2_TILT: u32 = 13;
pub const ZWP_TABLET_TOOL_V2_ROTATION: u32 = 14;
pub const ZWP_TABLET_TOOL_V2_SLIDER: u32 = 15;
pub const ZWP_TABLET_TOOL_V2_WHEEL: u32 = 16;
pub const ZWP_TABLET_TOOL_V2_BUTTON: u32 = 17;
pub const ZWP_TABLET_TOOL_V2_FRAME: u32 = 18;

unsafe extern "C" {
    // Core interface tables (libwayland-server).
    pub static wl_compositor_interface: wl_interface;
    pub static wl_surface_interface: wl_interface;
    pub static wl_region_interface: wl_interface;
    pub static wl_callback_interface: wl_interface;
    pub static wl_output_interface: wl_interface;
    pub static wl_subcompositor_interface: wl_interface;
    pub static wl_subsurface_interface: wl_interface;
    pub static wl_seat_interface: wl_interface;
    pub static wl_pointer_interface: wl_interface;
    pub static wl_keyboard_interface: wl_interface;
    pub static wl_touch_interface: wl_interface;
    pub static wl_data_device_manager_interface: wl_interface;
    pub static wl_data_device_interface: wl_interface;
    pub static wl_data_source_interface: wl_interface;
    pub static wl_data_offer_interface: wl_interface;
    pub static wl_buffer_interface: wl_interface;

    // Display + event loop.
    pub fn wl_display_create() -> *mut wl_display;
    pub fn wl_display_destroy(display: *mut wl_display);
    pub fn wl_display_destroy_clients(display: *mut wl_display);
    pub fn wl_display_add_socket(display: *mut wl_display, name: *const c_char) -> c_int;
    pub fn wl_display_add_socket_auto(display: *mut wl_display) -> *const c_char;
    pub fn wl_display_init_shm(display: *mut wl_display) -> c_int;
    pub fn wl_display_next_serial(display: *mut wl_display) -> u32;
    pub fn wl_display_get_event_loop(display: *mut wl_display) -> *mut wl_event_loop;
    pub fn wl_display_flush_clients(display: *mut wl_display);
    pub fn wl_display_set_global_filter(
        display: *mut wl_display,
        filter: wl_display_global_filter_func,
        data: *mut c_void,
    );
    pub fn wl_event_loop_dispatch(loop_: *mut wl_event_loop, timeout: c_int) -> c_int;
    pub fn wl_event_loop_get_fd(loop_: *mut wl_event_loop) -> c_int;

    // Globals + resources.
    pub fn wl_global_create(
        display: *mut wl_display,
        interface: *const wl_interface,
        version: c_int,
        data: *mut c_void,
        bind: wl_global_bind_func,
    ) -> *mut wl_global;
    pub fn wl_global_destroy(global: *mut wl_global);
    pub fn wl_client_create(display: *mut wl_display, fd: c_int) -> *mut wl_client;
    pub fn wl_client_destroy(client: *mut wl_client);
    pub fn wl_client_add_destroy_listener(client: *mut wl_client, listener: *mut wl_listener);
    pub fn wl_client_get_credentials(
        client: *const wl_client,
        pid: *mut c_int,
        uid: *mut c_uint,
        gid: *mut c_uint,
    );
    pub fn wl_client_get_object(client: *mut wl_client, id: u32) -> *mut wl_resource;

    pub fn wl_resource_create(
        client: *mut wl_client,
        interface: *const wl_interface,
        version: c_int,
        id: u32,
    ) -> *mut wl_resource;
    pub fn wl_resource_set_implementation(
        resource: *mut wl_resource,
        implementation: *const c_void,
        data: *mut c_void,
        destroy: Option<wl_resource_destroy_func>,
    );
    pub fn wl_resource_post_event(resource: *mut wl_resource, opcode: u32, ...);
    pub fn wl_resource_post_error(
        resource: *mut wl_resource,
        code: u32,
        message: *const c_char,
        ...
    );
    pub fn wl_resource_destroy(resource: *mut wl_resource);
    pub fn wl_resource_get_user_data(resource: *mut wl_resource) -> *mut c_void;
    pub fn wl_resource_set_user_data(resource: *mut wl_resource, data: *mut c_void);
    pub fn wl_resource_get_version(resource: *mut wl_resource) -> c_int;
    pub fn wl_resource_get_id(resource: *mut wl_resource) -> u32;
    pub fn wl_resource_get_client(resource: *mut wl_resource) -> *mut wl_client;
    pub fn wl_resource_instance_of(
        resource: *mut wl_resource,
        interface: *const wl_interface,
        implementation: *const c_void,
    ) -> c_int;

    // shm buffer accessors.
    pub fn wl_shm_buffer_get(resource: *mut wl_resource) -> *mut wl_shm_buffer;
    pub fn wl_shm_buffer_get_data(buffer: *mut wl_shm_buffer) -> *mut c_void;
    pub fn wl_shm_buffer_get_width(buffer: *mut wl_shm_buffer) -> i32;
    pub fn wl_shm_buffer_get_height(buffer: *mut wl_shm_buffer) -> i32;
    pub fn wl_shm_buffer_get_stride(buffer: *mut wl_shm_buffer) -> i32;
    pub fn wl_shm_buffer_get_format(buffer: *mut wl_shm_buffer) -> u32;
    pub fn wl_shm_buffer_begin_access(buffer: *mut wl_shm_buffer);
    pub fn wl_shm_buffer_end_access(buffer: *mut wl_shm_buffer);
}

// ----- request implementation vtables ------------------------------------

/// `wl_compositor` requests: create_surface, create_region.
#[repr(C)]
pub struct wl_compositor_interface_impl {
    pub create_surface: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub create_region: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_surface` requests through version 7 (opcodes 0..=11).
#[repr(C)]
pub struct wl_surface_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub attach: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, i32, i32),
    pub damage: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub frame: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_opaque_region: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub set_input_region: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub commit: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_buffer_transform: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32),
    pub set_buffer_scale: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32),
    pub damage_buffer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub offset: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub get_release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wl_region` requests: destroy, add, subtract.
#[repr(C)]
pub struct wl_region_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub add: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub subtract: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
}

/// `xdg_wm_base` requests: destroy, create_positioner, get_xdg_surface, pong.
#[repr(C)]
pub struct xdg_wm_base_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub create_positioner: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_xdg_surface:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub pong: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `xdg_positioner` requests (v1..v7): destroy, set_size, set_anchor_rect,
/// set_anchor, set_gravity, set_constraint_adjustment, set_offset,
/// set_reactive, set_parent_size, set_parent_configure.
#[repr(C)]
pub struct xdg_positioner_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_size: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub set_anchor_rect: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub set_anchor: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_gravity: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_constraint_adjustment: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_offset: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub set_reactive: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_parent_size: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub set_parent_configure: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `xdg_popup` requests (v1..v7): destroy, grab, reposition.
#[repr(C)]
pub struct xdg_popup_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub grab: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
    pub reposition: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
}

/// `xdg_surface` requests: destroy, get_toplevel, get_popup, set_window_geometry,
/// ack_configure.
#[repr(C)]
pub struct xdg_surface_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_toplevel: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_popup: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        u32,
        *mut wl_resource,
        *mut wl_resource,
    ),
    pub set_window_geometry:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub ack_configure: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wl_subcompositor` requests: destroy, get_subsurface.
#[repr(C)]
pub struct wl_subcompositor_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_subsurface: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        u32,
        *mut wl_resource,
        *mut wl_resource,
    ),
}

/// `wl_subsurface` requests: destroy, set_position, place_above, place_below,
/// set_sync, set_desync.
#[repr(C)]
pub struct wl_subsurface_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_position: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub place_above: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub place_below: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub set_sync: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_desync: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_output` v3+: release.
#[repr(C)]
pub struct wl_output_interface_impl {
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_data_device_manager` requests through version 3.
#[repr(C)]
pub struct wl_data_device_manager_interface_impl {
    pub create_data_source: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_data_device:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_data_device` v1 requests: start_drag, set_selection.
#[repr(C)]
pub struct wl_data_device_interface_impl {
    pub start_drag: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        *mut wl_resource,
        *mut wl_resource,
        *mut wl_resource,
        u32,
    ),
    pub set_selection:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
    /// `wl_data_device.release` (opcode 2, since v2).
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_data_source` v3 requests: offer, destroy, set_actions.
#[repr(C)]
pub struct wl_data_source_interface_impl {
    pub offer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_actions: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wl_data_offer` v3 requests: accept, receive, destroy, finish, set_actions.
#[repr(C)]
pub struct wl_data_offer_interface_impl {
    pub accept: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *const c_char),
    pub receive: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char, i32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub finish: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_actions: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
}

/// `ext_data_control_manager_v1` requests: create_data_source, get_data_device,
/// destroy.
#[repr(C)]
pub struct ext_data_control_manager_v1_interface_impl {
    pub create_data_source: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_data_device:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `ext_data_control_device_v1` requests: set_selection, destroy,
/// set_primary_selection.
#[repr(C)]
pub struct ext_data_control_device_v1_interface_impl {
    pub set_selection: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_primary_selection:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
}

/// `ext_data_control_source_v1` requests: offer, destroy.
#[repr(C)]
pub struct ext_data_control_source_v1_interface_impl {
    pub offer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `ext_data_control_offer_v1` requests: receive, destroy.
#[repr(C)]
pub struct ext_data_control_offer_v1_interface_impl {
    pub receive: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char, i32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_seat` requests: get_pointer, get_keyboard, get_touch, release.
#[repr(C)]
pub struct wl_seat_interface_impl {
    pub get_pointer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_keyboard: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_touch: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_pointer` requests: set_cursor (v1), release (v3).
/// Both must be implemented: `set_cursor` is a regular request every client
/// sends when changing its cursor, and libwayland aborts with "Implementation
/// of resource N of wl_pointer is NULL" if the function pointer is NULL.
#[repr(C)]
pub struct wl_pointer_interface_impl {
    pub set_cursor:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource, i32, i32),
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_keyboard` requests: release (v3).
#[repr(C)]
pub struct wl_keyboard_interface_impl {
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wl_touch` requests: release (v3).
#[repr(C)]
pub struct wl_touch_interface_impl {
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `xdg_toplevel` requests (xdg_wm_base v1): 14 entries in protocol order.
#[repr(C)]
pub struct xdg_toplevel_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_parent: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub set_title: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub set_app_id: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub show_window_menu:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32, i32, i32),
    pub move_: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
    pub resize: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32, u32),
    pub set_max_size: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub set_min_size: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub set_maximized: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub unset_maximized: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_fullscreen: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub unset_fullscreen: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_minimized: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_linux_dmabuf_v1` requests. The interface (v5) declares four: destroy,
/// create_params, get_default_feedback, get_surface_feedback. The DRM backend
/// binds v4 and implements all four; renderers without a discoverable main
/// device retain the legacy v3 bind.
#[repr(C)]
pub struct zwp_linux_dmabuf_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub create_params: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_default_feedback: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_surface_feedback:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zwp_linux_dmabuf_feedback_v1` requests: destroy.
#[repr(C)]
pub struct zwp_linux_dmabuf_feedback_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_linux_buffer_params_v1` requests: destroy, add, create, create_immed.
#[repr(C)]
pub struct zwp_linux_buffer_params_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub add: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, u32, u32, u32, u32, u32),
    pub create: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, u32, u32),
    pub create_immed:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, i32, i32, u32, u32),
    pub set_sampling_device: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_array),
}

/// `wl_buffer` requests: destroy.
#[repr(C)]
pub struct wl_buffer_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_viewporter` requests: destroy, get_viewport.
#[repr(C)]
pub struct wp_viewporter_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_viewport: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_viewport` requests: destroy, set_source, set_destination.
/// set_source uses 24.8 fixed-point (`wl_fixed_t` = i32).
#[repr(C)]
pub struct wp_viewport_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_source: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub set_destination: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
}

// matching slot to the impl struct.

// ----- extension protocol request vtables ---------------------------------
//
// libwayland indexes each `*_interface_impl` struct by request opcode, so the
// struct must carry every slot the advertised protocol version can dispatch.
// `declare_vtables!` below binds each struct to its interface and enforces that
// coverage against libwayland's own metadata; there is no hand-counted slot
// tally to keep in sync. Request signatures come verbatim from the protocol
// XML; argument types are the C ABI (object → *mut wl_resource, new_id → u32,
// fixed → i32, etc.).

/// `zxdg_output_manager_v1`: destroy, get_xdg_output.
#[repr(C)]
pub struct zxdg_output_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_xdg_output:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zxdg_output_v1`: destroy.
#[repr(C)]
pub struct zxdg_output_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zxdg_decoration_manager_v1`: destroy, get_toplevel_decoration.
#[repr(C)]
pub struct zxdg_decoration_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_toplevel_decoration:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zxdg_toplevel_decoration_v1`: destroy, set_mode, unset_mode.
#[repr(C)]
pub struct zxdg_toplevel_decoration_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_mode: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub unset_mode: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `xdg_activation_v1`: destroy, get_activation_token, activate.
#[repr(C)]
pub struct xdg_activation_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_activation_token: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub activate:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char, *mut wl_resource),
}

/// `xdg_activation_token_v1`: set_serial, set_app_id, set_surface, commit,
/// destroy.
#[repr(C)]
pub struct xdg_activation_token_v1_interface_impl {
    pub set_serial: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub set_app_id: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub set_surface: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
    pub commit: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_presentation`: destroy, feedback.
#[repr(C)]
pub struct wp_presentation_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub feedback: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
}

/// `wp_fractional_scale_manager_v1`: destroy, get_fractional_scale.
#[repr(C)]
pub struct wp_fractional_scale_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_fractional_scale:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_fractional_scale_v1`: destroy.
#[repr(C)]
pub struct wp_fractional_scale_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_tearing_control_manager_v1`: destroy, get_tearing_control.
#[repr(C)]
pub struct wp_tearing_control_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_tearing_control:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_tearing_control_v1`: set_presentation_hint, destroy.
#[repr(C)]
pub struct wp_tearing_control_v1_interface_impl {
    pub set_presentation_hint: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_content_type_manager_v1`: destroy, get_surface_content_type.
#[repr(C)]
pub struct wp_content_type_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_surface_content_type:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_content_type_v1`: destroy, set_content_type.
#[repr(C)]
pub struct wp_content_type_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_content_type: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `zwp_idle_inhibit_manager_v1`: destroy, create_inhibitor.
#[repr(C)]
pub struct zwp_idle_inhibit_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub create_inhibitor:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zwp_idle_inhibitor_v1`: destroy.
#[repr(C)]
pub struct zwp_idle_inhibitor_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `ext_idle_notifier_v1`: destroy, get_idle_notification, get_input_idle_notification.
#[repr(C)]
pub struct ext_idle_notifier_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_idle_notification:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, *mut wl_resource),
    pub get_input_idle_notification:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, *mut wl_resource),
}

/// `ext_idle_notification_v1`: destroy.
#[repr(C)]
pub struct ext_idle_notification_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_relative_pointer_manager_v1`: destroy, get_relative_pointer.
#[repr(C)]
pub struct zwp_relative_pointer_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_relative_pointer:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zwp_relative_pointer_v1`: destroy.
#[repr(C)]
pub struct zwp_relative_pointer_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_pointer_gestures_v1`: create swipe/pinch/hold objects and release.
#[repr(C)]
pub struct zwp_pointer_gestures_v1_interface_impl {
    pub get_swipe_gesture:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub get_pinch_gesture:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_hold_gesture:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

#[repr(C)]
pub struct zwp_pointer_gesture_swipe_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

#[repr(C)]
pub struct zwp_pointer_gesture_pinch_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

#[repr(C)]
pub struct zwp_pointer_gesture_hold_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_keyboard_shortcuts_inhibit_manager_v1`: destroy, inhibit_shortcuts.
#[repr(C)]
pub struct zwp_keyboard_shortcuts_inhibit_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub inhibit_shortcuts: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        u32,
        *mut wl_resource,
        *mut wl_resource,
    ),
}

/// `zwp_keyboard_shortcuts_inhibitor_v1`: destroy.
#[repr(C)]
pub struct zwp_keyboard_shortcuts_inhibitor_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_pointer_constraints_v1`: destroy, lock_pointer, confine_pointer.
#[repr(C)]
pub struct zwp_pointer_constraints_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub lock_pointer: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        u32,
        *mut wl_resource,
        *mut wl_resource,
        *mut wl_resource,
        u32,
    ),
    pub confine_pointer: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        u32,
        *mut wl_resource,
        *mut wl_resource,
        *mut wl_resource,
        u32,
    ),
}

/// `zwp_confined_pointer_v1`: destroy, set_region.
#[repr(C)]
pub struct zwp_confined_pointer_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_region: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
}

/// `zwp_locked_pointer_v1`: destroy, set_cursor_position_hint, set_region.
#[repr(C)]
pub struct zwp_locked_pointer_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_cursor_position_hint: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32),
    pub set_region: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
}

/// `tessera_shell_v1`: destroy, get_panel.
#[repr(C)]
pub struct tessera_shell_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_panel: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `tessera_shell_panel_v1`: destroy, ack_configure, set_reservation,
/// set_keyboard_interactivity, session_action, open_builtin, set_dock,
/// set_immersive, set_minimize_targets, set_live_previews, pong,
/// set_backdrop_bodies, set_paint_bounds, set_buffer_rect, set_backdrop_shapes.
#[repr(C)]
pub struct tessera_shell_panel_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub ack_configure: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_reservation: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub set_keyboard_interactivity: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub session_action: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub open_builtin: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_dock: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
    pub set_immersive: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_minimize_targets: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_array),
    pub set_live_previews: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_array),
    pub pong: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_backdrop_bodies: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_array),
    pub set_paint_bounds:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, u32, u32),
    pub set_buffer_rect: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, u32, u32),
    pub set_backdrop_shapes: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_array),
}

/// `ext_session_lock_manager_v1`: destroy, lock.
#[repr(C)]
pub struct ext_session_lock_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub lock: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `ext_session_lock_v1`: destroy, get_lock_surface, unlock_and_destroy.
#[repr(C)]
pub struct ext_session_lock_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_lock_surface: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        u32,
        *mut wl_resource,
        *mut wl_resource,
    ),
    pub unlock_and_destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `ext_session_lock_surface_v1`: destroy, ack_configure.
#[repr(C)]
pub struct ext_session_lock_surface_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub ack_configure: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_linux_drm_syncobj_manager_v1`: destroy, get_surface, import_timeline.
#[repr(C)]
pub struct wp_linux_drm_syncobj_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_surface: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub import_timeline: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, c_int),
}

/// `wp_linux_drm_syncobj_timeline_v1`: destroy.
#[repr(C)]
pub struct wp_linux_drm_syncobj_timeline_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_single_pixel_buffer_manager_v1`: destroy, create_u32_rgba_buffer.
#[repr(C)]
pub struct wp_single_pixel_buffer_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub create_u32_rgba_buffer:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, u32, u32, u32),
}

/// `wp_alpha_modifier_v1`: destroy, get_surface.
#[repr(C)]
pub struct wp_alpha_modifier_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_surface: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_alpha_modifier_surface_v1`: destroy, set_multiplier.
#[repr(C)]
pub struct wp_alpha_modifier_surface_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_multiplier: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_color_representation_manager_v1`: destroy, get_surface.
#[repr(C)]
pub struct wp_color_representation_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_surface: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_color_representation_surface_v1`: destroy, set_alpha_mode,
/// set_coefficients_and_range, set_chroma_location.
#[repr(C)]
pub struct wp_color_representation_surface_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_alpha_mode: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_coefficients_and_range:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
    pub set_chroma_location: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_fifo_manager_v1`: destroy, get_fifo.
#[repr(C)]
pub struct wp_fifo_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_fifo: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_fifo_v1`: set_barrier, wait_barrier, destroy.
#[repr(C)]
pub struct wp_fifo_v1_interface_impl {
    pub set_barrier: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub wait_barrier: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_commit_timing_manager_v1`: destroy, get_timer.
#[repr(C)]
pub struct wp_commit_timing_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_timer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_commit_timer_v1`: set_timestamp, destroy.
#[repr(C)]
pub struct wp_commit_timer_v1_interface_impl {
    pub set_timestamp: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, u32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `xdg_wm_dialog_v1`: destroy, get_xdg_dialog.
#[repr(C)]
pub struct xdg_wm_dialog_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_xdg_dialog:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `xdg_dialog_v1`: destroy, set_modal, unset_modal.
#[repr(C)]
pub struct xdg_dialog_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_modal: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub unset_modal: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `xdg_toplevel_icon_manager_v1`: destroy, create_icon, set_icon.
#[repr(C)]
pub struct xdg_toplevel_icon_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub create_icon: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_icon:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, *mut wl_resource),
}

/// `xdg_toplevel_icon_v1`: destroy, set_name, add_buffer.
#[repr(C)]
pub struct xdg_toplevel_icon_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_name: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub add_buffer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, i32),
}

/// `xdg_toplevel_tag_manager_v1`: destroy, set_toplevel_tag, set_toplevel_description.
#[repr(C)]
pub struct xdg_toplevel_tag_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_toplevel_tag:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, *const c_char),
    pub set_toplevel_description:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, *const c_char),
}

/// `wp_pointer_warp_v1`: destroy, warp_pointer.
#[repr(C)]
pub struct wp_pointer_warp_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub warp_pointer: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        *mut wl_resource,
        *mut wl_resource,
        i32,
        i32,
        u32,
    ),
}

/// `wp_security_context_manager_v1`: destroy, create_listener.
#[repr(C)]
pub struct wp_security_context_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub create_listener: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, c_int, c_int),
}

/// `wp_security_context_v1`: destroy, set_sandbox_engine, set_app_id,
/// set_instance_id, commit.
#[repr(C)]
pub struct wp_security_context_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_sandbox_engine: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub set_app_id: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub set_instance_id: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub commit: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_linux_drm_syncobj_surface_v1`: destroy, set_acquire_point, set_release_point.
#[repr(C)]
pub struct wp_linux_drm_syncobj_surface_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_acquire_point:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32, u32),
    pub set_release_point:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32, u32),
}

#[repr(C)]
pub struct zwp_tablet_manager_v2_interface_impl {
    pub get_tablet_seat:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

#[repr(C)]
pub struct zwp_tablet_seat_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

#[repr(C)]
pub struct zwp_tablet_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

#[repr(C)]
pub struct zwp_tablet_tool_v2_interface_impl {
    pub set_cursor:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource, i32, i32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `ext_foreign_toplevel_list_v1`: stop, destroy.
#[repr(C)]
pub struct ext_foreign_toplevel_list_v1_interface_impl {
    pub stop: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `ext_foreign_toplevel_handle_v1`: destroy.
#[repr(C)]
pub struct ext_foreign_toplevel_handle_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zxdg_exporter_v2`: destroy, export_toplevel.
#[repr(C)]
pub struct zxdg_exporter_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub export_toplevel:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zxdg_importer_v2`: destroy, import_toplevel.
#[repr(C)]
pub struct zxdg_importer_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub import_toplevel: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *const c_char),
}

/// `zxdg_exported_v2`: destroy.
#[repr(C)]
pub struct zxdg_exported_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zxdg_imported_v2`: destroy, set_parent_of.
#[repr(C)]
pub struct zxdg_imported_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_parent_of: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource),
}

/// `wp_cursor_shape_manager_v1`: destroy, get_pointer, get_tablet_tool_v2.
#[repr(C)]
pub struct wp_cursor_shape_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_pointer: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub get_tablet_tool_v2:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `wp_cursor_shape_device_v1`: destroy, set_shape.
#[repr(C)]
pub struct wp_cursor_shape_device_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_shape: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
}

/// `zwp_text_input_manager_v3`: destroy, get_text_input.
#[repr(C)]
pub struct zwp_text_input_manager_v3_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_text_input:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `zwp_text_input_v3` requests at v1 (8 opcodes). Opcode order: destroy,
/// enable, disable, set_surrounding_text, set_text_change_cause,
/// set_content_type, set_cursor_rectangle, commit. We bind at v1 so the three
/// v2-only requests (set_available_actions, show/hide_input_panel) are
/// unreachable.
#[repr(C)]
pub struct zwp_text_input_v3_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub enable: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub disable: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_surrounding_text:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char, i32, i32),
    pub set_text_change_cause: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_content_type: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
    pub set_cursor_rectangle:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, i32, i32, i32),
    pub commit: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_available_actions:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_array),
    pub show_input_panel: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub hide_input_panel: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_input_method_manager_v2`: get_input_method, destroy.
#[repr(C)]
pub struct zwp_input_method_manager_v2_interface_impl {
    pub get_input_method:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_input_method_v2`: commit_string, set_preedit_string,
/// delete_surrounding_text, commit, get_input_popup_surface, grab_keyboard,
/// destroy.
#[repr(C)]
pub struct zwp_input_method_v2_interface_impl {
    pub commit_string: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char),
    pub set_preedit_string:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *const c_char, i32, i32),
    pub delete_surrounding_text: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
    pub commit: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_input_popup_surface:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub grab_keyboard: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_input_popup_surface_v2`: destroy.
#[repr(C)]
pub struct zwp_input_popup_surface_v2_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_input_method_keyboard_grab_v2`: release.
#[repr(C)]
pub struct zwp_input_method_keyboard_grab_v2_interface_impl {
    pub release: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `zwp_virtual_keyboard_manager_v1`: create_virtual_keyboard.
#[repr(C)]
pub struct zwp_virtual_keyboard_manager_v1_interface_impl {
    pub create_virtual_keyboard:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
}

/// `zwp_virtual_keyboard_v1`: keymap, key, modifiers, destroy.
#[repr(C)]
pub struct zwp_virtual_keyboard_v1_interface_impl {
    pub keymap: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, i32, u32),
    pub key: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, u32),
    pub modifiers: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, u32, u32),
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

// ----- color-management-v1 (staging) --------------------------------------
//
// The generated interface tables carry the full XML v3 request set, and
// libwayland indexes these structs by opcode, so every slot exists even
// though the global is advertised at v1. Requests marked since=2/3 must not
// be sent by clients bound at v1; those slots will be wired to stubs posting
// `wp_color_manager_v1.error.unsupported_feature` when the
// extensions/color_management module lands (mirroring how the codebase posts
// protocol errors for feature-gated requests).

/// `wp_color_manager_v1` requests (XML v3): destroy, get_output, get_surface,
/// get_surface_feedback, create_icc_creator, create_parametric_creator,
/// create_windows_scrgb, get_image_description (since 2),
/// create_windows_bt2100 (since 3).
#[repr(C)]
pub struct wp_color_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_output: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub get_surface: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub get_surface_feedback:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub create_icc_creator: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub create_parametric_creator: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub create_windows_scrgb: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_image_description:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
    pub create_windows_bt2100: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_color_management_output_v1`: destroy, get_image_description.
#[repr(C)]
pub struct wp_color_management_output_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_image_description: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_color_management_surface_v1`: destroy, set_image_description,
/// unset_image_description.
#[repr(C)]
pub struct wp_color_management_surface_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub set_image_description:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, u32),
    pub unset_image_description: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `wp_color_management_surface_feedback_v1`: destroy, get_preferred,
/// get_preferred_parametric.
#[repr(C)]
pub struct wp_color_management_surface_feedback_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_preferred: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub get_preferred_parametric: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_image_description_creator_icc_v1`: create (destructor), set_icc_file.
/// set_icc_file takes an fd (int), a byte offset and a length.
#[repr(C)]
pub struct wp_image_description_creator_icc_v1_interface_impl {
    pub create: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_icc_file: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, i32, u32, u32),
}

/// `wp_image_description_creator_params_v1`: create (destructor),
/// set_tf_named, set_tf_power, set_primaries_named, set_primaries,
/// set_luminances, set_mastering_display_primaries, set_mastering_luminance,
/// set_max_cll, set_max_fall. The two primaries requests take eight CIE 1931
/// xy chromaticity coordinates (int, value * 1M) each.
#[repr(C)]
pub struct wp_image_description_creator_params_v1_interface_impl {
    pub create: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_tf_named: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_tf_power: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_primaries_named: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_primaries: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
    ),
    pub set_luminances: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32, u32),
    pub set_mastering_display_primaries: unsafe extern "C" fn(
        *mut wl_client,
        *mut wl_resource,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
    ),
    pub set_mastering_luminance: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, u32),
    pub set_max_cll: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
    pub set_max_fall: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

/// `wp_image_description_v1`: destroy, get_information.
#[repr(C)]
pub struct wp_image_description_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_information: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32),
}

// `wp_image_description_info_v1` declares no requests (the server streams
// events and the `done` event destroys the object), so there is no request
// vtable — same situation as `wl_callback`.

/// `wp_image_description_reference_v1`: destroy.
#[repr(C)]
pub struct wp_image_description_reference_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
}

/// `xdg_toplevel_drag_manager_v1`: destroy, get_xdg_toplevel_drag.
#[repr(C)]
pub struct xdg_toplevel_drag_manager_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub get_xdg_toplevel_drag:
        unsafe extern "C" fn(*mut wl_client, *mut wl_resource, u32, *mut wl_resource),
}

/// `xdg_toplevel_drag_v1`: destroy, attach.
#[repr(C)]
pub struct xdg_toplevel_drag_v1_interface_impl {
    pub destroy: unsafe extern "C" fn(*mut wl_client, *mut wl_resource),
    pub attach: unsafe extern "C" fn(*mut wl_client, *mut wl_resource, *mut wl_resource, i32, i32),
}

pub const XDG_TOPLEVEL_DRAG_MANAGER_V1_ERROR_INVALID_SOURCE: u32 = 0;
pub const XDG_TOPLEVEL_DRAG_V1_ERROR_TOPLEVEL_ATTACHED: u32 = 0;
pub const XDG_TOPLEVEL_DRAG_V1_ERROR_ONGOING_DRAG: u32 = 1;

// ----- vtable admission ---------------------------------------------------
//
// libwayland indexes a request vtable by opcode: a request with opcode N calls
// `impl[N]`. The slot count an interface needs is therefore *derived* from the
// protocol version the server advertises for that resource — it is never
// hand-counted. `declare_vtables!` binds each impl struct to the libwayland
// interface it implements; `checked_resource_create` refuses to hand a client
// an object whose advertised version would index past the end of the struct.
// Adding a request to a protocol without widening the struct fails the build
// (shape assert) or the first bind (admission assert) — never silently.

macro_rules! declare_vtables {
    ($($iface:ident => $impl:ty),+ $(,)?) => {
        $(
            const _: () = assert!(
                std::mem::size_of::<$impl>() % std::mem::size_of::<*const ()>() == 0,
                concat!(stringify!($impl), " must be a plain array of function pointers"),
            );
        )+

        /// Request-vtable slot count for `interface`, or `None` for an
        /// interface the server does not implement (e.g. `wl_callback`, whose
        /// vtable libwayland never indexes on the server side).
        pub(crate) fn impl_slots_for(interface: *const wl_interface) -> Option<usize> {
            $(
                if std::ptr::eq(interface, unsafe { &$iface as *const wl_interface }) {
                    return Some(
                        std::mem::size_of::<$impl>() / std::mem::size_of::<*const ()>(),
                    );
                }
            )+
            None
        }

        /// Every declared vtable as `(interface name, interface, slot count)`,
        /// for admission auditing.
        #[cfg(test)]
        pub(crate) fn vtable_registry() -> Vec<(&'static str, *const wl_interface, usize)> {
            vec![
                $(
                    (stringify!($iface), unsafe { &$iface as *const wl_interface },
                     std::mem::size_of::<$impl>() / std::mem::size_of::<*const ()>()),
                )+
            ]
        }
    };
}

declare_vtables! {
    wl_compositor_interface => wl_compositor_interface_impl,
    wl_surface_interface => wl_surface_interface_impl,
    wl_region_interface => wl_region_interface_impl,
    xdg_wm_base_interface => xdg_wm_base_interface_impl,
    xdg_positioner_interface => xdg_positioner_interface_impl,
    xdg_popup_interface => xdg_popup_interface_impl,
    xdg_surface_interface => xdg_surface_interface_impl,
    wl_subcompositor_interface => wl_subcompositor_interface_impl,
    wl_subsurface_interface => wl_subsurface_interface_impl,
    wl_output_interface => wl_output_interface_impl,
    wl_data_device_manager_interface => wl_data_device_manager_interface_impl,
    wl_data_device_interface => wl_data_device_interface_impl,
    wl_data_source_interface => wl_data_source_interface_impl,
    wl_data_offer_interface => wl_data_offer_interface_impl,
    ext_data_control_manager_v1_interface => ext_data_control_manager_v1_interface_impl,
    ext_data_control_device_v1_interface => ext_data_control_device_v1_interface_impl,
    ext_data_control_source_v1_interface => ext_data_control_source_v1_interface_impl,
    ext_data_control_offer_v1_interface => ext_data_control_offer_v1_interface_impl,
    wl_seat_interface => wl_seat_interface_impl,
    wl_pointer_interface => wl_pointer_interface_impl,
    wl_keyboard_interface => wl_keyboard_interface_impl,
    wl_touch_interface => wl_touch_interface_impl,
    xdg_toplevel_interface => xdg_toplevel_interface_impl,
    zwp_linux_dmabuf_v1_interface => zwp_linux_dmabuf_v1_interface_impl,
    zwp_linux_dmabuf_feedback_v1_interface => zwp_linux_dmabuf_feedback_v1_interface_impl,
    zwp_linux_buffer_params_v1_interface => zwp_linux_buffer_params_v1_interface_impl,
    wl_buffer_interface => wl_buffer_interface_impl,
    wp_viewporter_interface => wp_viewporter_interface_impl,
    wp_viewport_interface => wp_viewport_interface_impl,
    zxdg_output_manager_v1_interface => zxdg_output_manager_v1_interface_impl,
    zxdg_output_v1_interface => zxdg_output_v1_interface_impl,
    zxdg_decoration_manager_v1_interface => zxdg_decoration_manager_v1_interface_impl,
    zxdg_toplevel_decoration_v1_interface => zxdg_toplevel_decoration_v1_interface_impl,
    xdg_activation_v1_interface => xdg_activation_v1_interface_impl,
    xdg_activation_token_v1_interface => xdg_activation_token_v1_interface_impl,
    wp_presentation_interface => wp_presentation_interface_impl,
    wp_fractional_scale_manager_v1_interface => wp_fractional_scale_manager_v1_interface_impl,
    wp_fractional_scale_v1_interface => wp_fractional_scale_v1_interface_impl,
    wp_tearing_control_manager_v1_interface => wp_tearing_control_manager_v1_interface_impl,
    wp_tearing_control_v1_interface => wp_tearing_control_v1_interface_impl,
    wp_content_type_manager_v1_interface => wp_content_type_manager_v1_interface_impl,
    wp_content_type_v1_interface => wp_content_type_v1_interface_impl,
    zwp_idle_inhibit_manager_v1_interface => zwp_idle_inhibit_manager_v1_interface_impl,
    zwp_idle_inhibitor_v1_interface => zwp_idle_inhibitor_v1_interface_impl,
    ext_idle_notifier_v1_interface => ext_idle_notifier_v1_interface_impl,
    ext_idle_notification_v1_interface => ext_idle_notification_v1_interface_impl,
    zwp_relative_pointer_manager_v1_interface => zwp_relative_pointer_manager_v1_interface_impl,
    zwp_relative_pointer_v1_interface => zwp_relative_pointer_v1_interface_impl,
    zwp_pointer_gestures_v1_interface => zwp_pointer_gestures_v1_interface_impl,
    zwp_pointer_gesture_swipe_v1_interface => zwp_pointer_gesture_swipe_v1_interface_impl,
    zwp_pointer_gesture_pinch_v1_interface => zwp_pointer_gesture_pinch_v1_interface_impl,
    zwp_pointer_gesture_hold_v1_interface => zwp_pointer_gesture_hold_v1_interface_impl,
    zwp_keyboard_shortcuts_inhibit_manager_v1_interface => zwp_keyboard_shortcuts_inhibit_manager_v1_interface_impl,
    zwp_keyboard_shortcuts_inhibitor_v1_interface => zwp_keyboard_shortcuts_inhibitor_v1_interface_impl,
    zwp_pointer_constraints_v1_interface => zwp_pointer_constraints_v1_interface_impl,
    zwp_confined_pointer_v1_interface => zwp_confined_pointer_v1_interface_impl,
    zwp_locked_pointer_v1_interface => zwp_locked_pointer_v1_interface_impl,
    ext_session_lock_manager_v1_interface => ext_session_lock_manager_v1_interface_impl,
    ext_session_lock_v1_interface => ext_session_lock_v1_interface_impl,
    ext_session_lock_surface_v1_interface => ext_session_lock_surface_v1_interface_impl,
    tessera_shell_v1_interface => tessera_shell_v1_interface_impl,
    tessera_shell_panel_v1_interface => tessera_shell_panel_v1_interface_impl,
    wp_linux_drm_syncobj_manager_v1_interface => wp_linux_drm_syncobj_manager_v1_interface_impl,
    wp_single_pixel_buffer_manager_v1_interface => wp_single_pixel_buffer_manager_v1_interface_impl,
    wp_alpha_modifier_v1_interface => wp_alpha_modifier_v1_interface_impl,
    wp_alpha_modifier_surface_v1_interface => wp_alpha_modifier_surface_v1_interface_impl,
    wp_color_representation_manager_v1_interface => wp_color_representation_manager_v1_interface_impl,
    wp_color_representation_surface_v1_interface => wp_color_representation_surface_v1_interface_impl,
    wp_fifo_manager_v1_interface => wp_fifo_manager_v1_interface_impl,
    wp_fifo_v1_interface => wp_fifo_v1_interface_impl,
    wp_commit_timing_manager_v1_interface => wp_commit_timing_manager_v1_interface_impl,
    wp_commit_timer_v1_interface => wp_commit_timer_v1_interface_impl,
    xdg_wm_dialog_v1_interface => xdg_wm_dialog_v1_interface_impl,
    xdg_dialog_v1_interface => xdg_dialog_v1_interface_impl,
    xdg_toplevel_icon_manager_v1_interface => xdg_toplevel_icon_manager_v1_interface_impl,
    xdg_toplevel_icon_v1_interface => xdg_toplevel_icon_v1_interface_impl,
    xdg_toplevel_tag_manager_v1_interface => xdg_toplevel_tag_manager_v1_interface_impl,
    wp_pointer_warp_v1_interface => wp_pointer_warp_v1_interface_impl,
    wp_security_context_manager_v1_interface => wp_security_context_manager_v1_interface_impl,
    wp_security_context_v1_interface => wp_security_context_v1_interface_impl,
    wp_linux_drm_syncobj_timeline_v1_interface => wp_linux_drm_syncobj_timeline_v1_interface_impl,
    wp_linux_drm_syncobj_surface_v1_interface => wp_linux_drm_syncobj_surface_v1_interface_impl,
    zwp_tablet_manager_v2_interface => zwp_tablet_manager_v2_interface_impl,
    zwp_tablet_seat_v2_interface => zwp_tablet_seat_v2_interface_impl,
    zwp_tablet_v2_interface => zwp_tablet_v2_interface_impl,
    zwp_tablet_tool_v2_interface => zwp_tablet_tool_v2_interface_impl,
    ext_foreign_toplevel_list_v1_interface => ext_foreign_toplevel_list_v1_interface_impl,
    ext_foreign_toplevel_handle_v1_interface => ext_foreign_toplevel_handle_v1_interface_impl,
    zxdg_exporter_v2_interface => zxdg_exporter_v2_interface_impl,
    zxdg_importer_v2_interface => zxdg_importer_v2_interface_impl,
    zxdg_exported_v2_interface => zxdg_exported_v2_interface_impl,
    zxdg_imported_v2_interface => zxdg_imported_v2_interface_impl,
    wp_cursor_shape_manager_v1_interface => wp_cursor_shape_manager_v1_interface_impl,
    wp_cursor_shape_device_v1_interface => wp_cursor_shape_device_v1_interface_impl,
    zwp_text_input_manager_v3_interface => zwp_text_input_manager_v3_interface_impl,
    zwp_text_input_v3_interface => zwp_text_input_v3_interface_impl,
    zwp_input_method_manager_v2_interface => zwp_input_method_manager_v2_interface_impl,
    zwp_input_method_v2_interface => zwp_input_method_v2_interface_impl,
    zwp_input_popup_surface_v2_interface => zwp_input_popup_surface_v2_interface_impl,
    zwp_input_method_keyboard_grab_v2_interface => zwp_input_method_keyboard_grab_v2_interface_impl,
    zwp_virtual_keyboard_manager_v1_interface => zwp_virtual_keyboard_manager_v1_interface_impl,
    zwp_virtual_keyboard_v1_interface => zwp_virtual_keyboard_v1_interface_impl,
    wp_color_manager_v1_interface => wp_color_manager_v1_interface_impl,
    wp_color_management_output_v1_interface => wp_color_management_output_v1_interface_impl,
    wp_color_management_surface_v1_interface => wp_color_management_surface_v1_interface_impl,
    wp_color_management_surface_feedback_v1_interface => wp_color_management_surface_feedback_v1_interface_impl,
    wp_image_description_creator_icc_v1_interface => wp_image_description_creator_icc_v1_interface_impl,
    wp_image_description_creator_params_v1_interface => wp_image_description_creator_params_v1_interface_impl,
    wp_image_description_v1_interface => wp_image_description_v1_interface_impl,
    wp_image_description_reference_v1_interface => wp_image_description_reference_v1_interface_impl,
    xdg_toplevel_drag_manager_v1_interface => xdg_toplevel_drag_manager_v1_interface_impl,
    xdg_toplevel_drag_v1_interface => xdg_toplevel_drag_v1_interface_impl,
}

/// Request-opcode slots libwayland indexes for `interface` at `version`.
///
/// A message's `since` version is the leading digit of its signature (`"3"`,
/// `"4iiii"`); messages from version 1 carry no digit. Methods are ordered by
/// opcode, so the highest opcode with `since <= version` is the last slot
/// libwayland can reach.
///
/// # Safety
/// `interface` must point at a valid libwayland interface table.
pub(crate) unsafe fn required_request_slots(interface: *const wl_interface, version: i32) -> usize {
    let iface = unsafe { &*interface };
    let mut slots = 0usize;
    for opcode in 0..iface.method_count.max(0) as usize {
        let message = unsafe { &*iface.methods.add(opcode) };
        if unsafe { message_since(message.signature) } <= version {
            slots = opcode + 1;
        }
    }
    slots
}

unsafe fn message_since(signature: *const c_char) -> i32 {
    if signature.is_null() {
        return 1;
    }
    let first = unsafe { *signature } as u8;
    if first.is_ascii_digit() && first != b'0' {
        (first - b'0') as i32
    } else {
        1
    }
}

// ----- advertised interface versions -------------------------------------
//
// The highest version this server ever binds on a resource of each interface.
// libwayland indexes `impl[opcode]` for every request the bound version
// advertises, so these are the versions the vtable audit checks against. A
// global's version is passed verbatim to `wl_global_create`; sub-objects
// inherit their parent's. Interfaces we advertise below their protocol maximum
// are pinned here so the audit and the bind sites cannot drift.
pub(crate) const V_WL_COMPOSITOR: i32 = 7;
pub(crate) const V_WL_SURFACE: i32 = V_WL_COMPOSITOR;
pub(crate) const V_XDG_WM_BASE: i32 = 7;
pub(crate) const V_XDG_POSITIONER: i32 = V_XDG_WM_BASE;
pub(crate) const V_XDG_POPUP: i32 = V_XDG_WM_BASE;
pub(crate) const V_WL_DATA_DEVICE_MANAGER: i32 = 4;
pub(crate) const V_ZWP_TEXT_INPUT_MANAGER_V3: i32 = 2;
pub(crate) const V_ZWP_TEXT_INPUT_V3: i32 = V_ZWP_TEXT_INPUT_MANAGER_V3;

fn interface_name(interface: *const wl_interface) -> String {
    let name = unsafe { (*interface).name };
    if name.is_null() {
        "<unnamed>".to_owned()
    } else {
        unsafe { std::ffi::CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    }
}

/// The highest version this server advertises for `interface`: libwayland's
/// declared maximum, capped by the pinned override where the server binds
/// below it ([`V_WL_COMPOSITOR`] and friends).
fn advertised_version(interface: *const wl_interface) -> i32 {
    let declared = unsafe { (*interface).version };
    for (candidate, cap) in unsafe {
        [
            (
                &wl_compositor_interface as *const wl_interface,
                V_WL_COMPOSITOR,
            ),
            (&wl_surface_interface as *const wl_interface, V_WL_SURFACE),
            (&xdg_wm_base_interface as *const wl_interface, V_XDG_WM_BASE),
            (
                &xdg_positioner_interface as *const wl_interface,
                V_XDG_POSITIONER,
            ),
            (&xdg_popup_interface as *const wl_interface, V_XDG_POPUP),
            (
                &wl_data_device_manager_interface as *const wl_interface,
                V_WL_DATA_DEVICE_MANAGER,
            ),
            (
                &zwp_text_input_manager_v3_interface as *const wl_interface,
                V_ZWP_TEXT_INPUT_MANAGER_V3,
            ),
            (
                &zwp_text_input_v3_interface as *const wl_interface,
                V_ZWP_TEXT_INPUT_V3,
            ),
        ]
    } {
        if std::ptr::eq(interface, candidate) {
            return declared.min(cap);
        }
    }
    declared
}

/// Register a Wayland global, refusing to advertise a version that exceeds
/// libwayland's declared interface version, the server's pinned cap in
/// [`advertised_version`], or the request vtable's slot count.
///
/// # Safety
/// Same contract as `wl_global_create`: `display` must be a live display and
/// `interface` a valid table.
pub(crate) unsafe fn checked_global_create(
    display: *mut wl_display,
    interface: *const wl_interface,
    version: c_int,
    data: *mut c_void,
    bind: wl_global_bind_func,
) -> *mut wl_global {
    let max_advertised = advertised_version(interface);
    assert!(
        (1..=max_advertised).contains(&version),
        "global `{}` advertised at version {version}, outside valid range 1..={max_advertised}",
        interface_name(interface),
    );
    if let Some(slots) = impl_slots_for(interface) {
        let required = unsafe { required_request_slots(interface, version) };
        assert!(
            slots >= required,
            "request vtable for global `{}` has {slots} slot(s), but version {version} lets \
             libwayland index {required}; widen the `*_interface_impl` struct",
            interface_name(interface),
        );
    }
    unsafe { wl_global_create(display, interface, version, data, bind) }
}

/// Core checked resource constructor: validates that `version` is within
/// libwayland's declared interface range and that the server's request vtable
/// covers every opcode reachable at `version` (ADR-0006, ADR-0193, ADR-0303).
///
/// Production code must call one of the three role-specific constructors
/// ([`checked_bound_resource_create`], [`checked_child_resource_create`], or
/// [`checked_fixed_v1_resource_create`]) so negotiated versions are never
/// hand-typed or silently clamped.
///
/// # Safety
/// Same contract as `wl_resource_create`: `client` must be a live client and
/// `interface` a valid table.
#[cfg(not(test))]
unsafe fn checked_resource_create(
    client: *mut wl_client,
    interface: *const wl_interface,
    version: c_int,
    id: u32,
) -> *mut wl_resource {
    unsafe { checked_resource_create_inner(client, interface, version, id) }
}

/// Test-only visibility for [`checked_resource_create_inner`].
///
/// # Safety
/// Same contract as `wl_resource_create`.
#[cfg(test)]
pub(crate) unsafe fn checked_resource_create(
    client: *mut wl_client,
    interface: *const wl_interface,
    version: c_int,
    id: u32,
) -> *mut wl_resource {
    unsafe { checked_resource_create_inner(client, interface, version, id) }
}

unsafe fn checked_resource_create_inner(
    client: *mut wl_client,
    interface: *const wl_interface,
    version: c_int,
    id: u32,
) -> *mut wl_resource {
    let declared = unsafe { (*interface).version };
    assert!(
        (1..=declared).contains(&version),
        "resource `{}` created at version {version}, outside protocol range 1..={declared}",
        interface_name(interface),
    );
    if let Some(slots) = impl_slots_for(interface) {
        let required = unsafe { required_request_slots(interface, version) };
        assert!(
            slots >= required,
            "request vtable for `{}` has {slots} slot(s), but version {version} lets \
             libwayland index {required}; widen the `*_interface_impl` struct",
            interface_name(interface),
        );
    }
    unsafe { wl_resource_create(client, interface, version, id) }
}

/// Create the resource for a `wl_registry.bind` callback, preserving the exact
/// `version` negotiated with the client (ADR-0303).
///
/// # Safety
/// Same contract as `wl_resource_create`.
pub(crate) unsafe fn checked_bound_resource_create(
    client: *mut wl_client,
    interface: *const wl_interface,
    version: u32,
    id: u32,
) -> *mut wl_resource {
    let Ok(version) = c_int::try_from(version) else {
        log::error!("Wayland global bind supplied an unrepresentable resource version");
        return std::ptr::null_mut();
    };
    unsafe { checked_resource_create_inner(client, interface, version, id) }
}

/// Create a child resource that inherits its parent resource's negotiated
/// Wayland version (the Wayland specification's versioning rule for factory-
/// created objects), while enforcing vtable admission (ADR-0303).
///
/// # Safety
/// `client` and `parent` must be live libwayland objects and `interface` a
/// valid table.
pub(crate) unsafe fn checked_child_resource_create(
    client: *mut wl_client,
    parent: *mut wl_resource,
    interface: *const wl_interface,
    id: u32,
) -> *mut wl_resource {
    let version = unsafe { wl_resource_get_version(parent) };
    unsafe { checked_resource_create_inner(client, interface, version, id) }
}

/// Create a Wayland specification-fixed version-1 resource (`wl_callback` or
/// `wl_buffer`), refusing any other interface so child objects cannot
/// accidentally hardcode version 1 (ADR-0303).
///
/// # Safety
/// Same contract as `wl_resource_create`.
pub(crate) unsafe fn checked_fixed_v1_resource_create(
    client: *mut wl_client,
    interface: *const wl_interface,
    id: u32,
) -> *mut wl_resource {
    let is_fixed_v1 = unsafe {
        std::ptr::eq(interface, &wl_callback_interface as *const wl_interface)
            || std::ptr::eq(interface, &wl_buffer_interface as *const wl_interface)
    };
    assert!(
        is_fixed_v1,
        "checked_fixed_v1_resource_create only permits wl_callback and wl_buffer, got `{}`",
        interface_name(interface),
    );
    unsafe { checked_resource_create_inner(client, interface, 1, id) }
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    #[test]
    fn test_inv_data_device_manager_slots_track_bind_version() {
        // v3 advertises create_data_source + get_data_device; `release` is v4.
        assert_eq!(
            unsafe { required_request_slots(&wl_data_device_manager_interface, 3) },
            2
        );
        assert_eq!(
            unsafe { required_request_slots(&wl_data_device_manager_interface, 4) },
            3
        );
    }

    #[test]
    fn test_inv_data_device_slots_track_bind_version() {
        // `release` is since v2; the seat's data device is advertised at v3.
        assert_eq!(
            unsafe { required_request_slots(&wl_data_device_interface, 3) },
            3
        );
    }

    #[test]
    fn test_inv_declared_slot_counts_match_libwayland() {
        // Every declared vtable must cover each request the interface can
        // dispatch at the version this server advertises. The required count is
        // derived from libwayland's own metadata, so a hand-typed tally can
        // never diverge from the protocol again.
        let mut report = String::new();
        for (name, iface, slots) in vtable_registry() {
            let advertised = advertised_version(iface);
            let required = unsafe { required_request_slots(iface, advertised) };
            if slots < required {
                report.push_str(&format!(
                    "{name}: {slots} slot(s) < {required} required at v{advertised}\n"
                ));
            }
        }
        assert!(report.is_empty(), "uncovered vtables:\n{report}");
    }

    #[test]
    #[should_panic(
        expected = "checked_fixed_v1_resource_create only permits wl_callback and wl_buffer"
    )]
    fn test_inv_fixed_v1_rejects_non_fixed_interfaces() {
        unsafe {
            let _ = checked_fixed_v1_resource_create(
                std::ptr::null_mut(),
                &zwp_pointer_gesture_hold_v1_interface,
                1,
            );
        }
    }

    #[test]
    #[should_panic(expected = "outside protocol range")]
    fn test_inv_resource_create_rejects_zero_version() {
        unsafe {
            let _ =
                checked_resource_create(std::ptr::null_mut(), &zwp_text_input_v3_interface, 0, 1);
        }
    }
}
