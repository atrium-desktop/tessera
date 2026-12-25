//! Echo — one presentation layer for transient banners and retained notifications.
//! The compositor owns history. Only live posts start a banner lifetime.

pub mod card;
pub mod center;
pub mod layout;
mod toast;

pub use center::Echo;
pub use toast::{EchoToast, TOAST_TTL};
