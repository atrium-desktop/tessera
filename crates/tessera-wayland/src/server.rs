mod clipboard;
pub mod input;
mod interaction_domain;
mod launch;
mod lifecycle;
#[cfg(test)]
pub(crate) use scene::{effective_opaque_region, effective_surface_opacity};
mod scene;
#[cfg(test)]
pub(crate) use lifecycle::SocketSpec;
pub(crate) use lifecycle::attach_client;
pub(crate) use scene::{surface_dmabuf_at, surface_pixels_at};
mod window_manager;
mod window_set;

pub use clipboard::ClipboardError;
pub(crate) use clipboard::{
    OwnedSelection, SeatClipboard, Selection, SelectionSourceKind, dispatch_offer_receive,
    handle_selection_source_destroyed, replace_clipboard_selection,
    reseat_client_data_control_devices, revoke_client_clipboard_offers,
};
pub use input::accessibility::{KeyboardAccessibilityFilter, StickyState};
pub(crate) use launch::{PendingLaunchPlacement, take_pending_launch_placement};
#[cfg(test)]
pub(crate) use scene::client_cursor_surface_from_rec;
pub use scene::{ClientCursorSurface, DesktopFrameSets, PresentedSurfaces};
pub use window_set::{Derived, Signature};
