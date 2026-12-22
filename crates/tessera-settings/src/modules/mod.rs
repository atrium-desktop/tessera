mod about;
#[cfg(feature = "miracast")]
mod cast;
#[cfg(feature = "miracast")]
pub(crate) use cast::CastModule;
mod accessibility;
mod appearance;
pub(crate) mod display;
mod dock;
mod hot_zones;
mod input;
mod power;
mod privacy;
mod sound;
mod users;
mod wallpaper;

pub(crate) use about::AboutModule;
pub(crate) use accessibility::AccessibilityModule;
pub(crate) use appearance::AppearanceModule;
pub(crate) use display::DisplayModule;
pub(crate) use dock::DockModule;
pub(crate) use hot_zones::HotZonesModule;
pub(crate) use input::InputModule;
pub(crate) use power::PowerModule;
pub(crate) use privacy::PrivacyModule;
pub(crate) use sound::SoundModule;
pub(crate) use users::UsersModule;
pub(crate) use wallpaper::WallpaperModule;
