mod accessibility;
mod appearance;
pub(crate) mod display;
mod dock;
mod hot_zones;
mod input;
mod power;
mod unavailable;

pub(crate) use accessibility::AccessibilityModule;
pub(crate) use appearance::AppearanceModule;
pub(crate) use display::DisplayModule;
pub(crate) use dock::DockModule;
pub(crate) use hot_zones::HotZonesModule;
pub(crate) use input::InputModule;
pub(crate) use power::PowerModule;
pub(crate) use unavailable::UnavailableModule;
