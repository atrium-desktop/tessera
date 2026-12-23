//! Echo — one presentation layer for transient banners and retained notifications.
//! The compositor owns history. Only live posts start a banner lifetime.

pub(super) mod card;
#[cfg(feature = "chrome-control-center")]
pub(super) mod center;
pub(super) mod layout;
mod toast;

pub use toast::EchoToast;
