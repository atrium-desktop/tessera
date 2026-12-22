//! The built-in module set, in stable sidebar order.

use crate::module::ModuleRegistry;
#[cfg(feature = "miracast")]
use crate::modules::CastModule;
use crate::modules::{
    AccessibilityModule, AppearanceModule, DisplayModule, DockModule, HotZonesModule, InputModule,
    PowerModule, PrivacyModule, SoundModule, UsersModule, WallpaperModule,
};

/// Construct the built-in module set in stable navigation order.
pub fn builtin_modules() -> ModuleRegistry {
    with_device(crate::app::device::Device::default())
}

pub(crate) fn with_device(device: crate::app::device::Device) -> ModuleRegistry {
    with_local_data(
        device,
        UsersModule::new(String::new(), Vec::new()),
        PrivacyModule::empty(),
    )
}

pub(crate) fn with_local_data(
    device: crate::app::device::Device,
    users: UsersModule,
    privacy: PrivacyModule,
) -> ModuleRegistry {
    let mut modules = ModuleRegistry::default();
    modules.register(DisplayModule::new());
    #[cfg(feature = "miracast")]
    modules.register(CastModule::default());
    modules.register(InputModule::new());
    modules.register(PowerModule::new());
    modules.register(AppearanceModule::new());
    modules.register(WallpaperModule::new());
    modules.register(SoundModule::default());
    modules.register(DockModule::new());
    modules.register(HotZonesModule::default());
    modules.register(AccessibilityModule::new());
    modules.register(users);
    modules.register(privacy);
    modules.register(crate::modules::AboutModule(device));
    modules
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::module::{ModuleCategory, ModuleId};

    #[test]
    fn built_in_modules_have_stable_routes() {
        let modules = builtin_modules();
        let expected = vec![
            "display",
            #[cfg(feature = "miracast")]
            "cast",
            "input",
            "power",
            "appearance",
            "wallpaper",
            "sound",
            "dock",
            "hot-zones",
            "accessibility",
            "users",
            "privacy",
            "about",
        ];
        assert_eq!(
            modules
                .metadata()
                .map(|module| module.id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn every_built_in_registration_is_accepted() {
        // `register` refuses duplicates instead of panicking; the built-in set
        // must never trip that refusal.
        let modules = builtin_modules();
        let ids: HashSet<_> = modules.metadata().map(|module| module.id).collect();
        assert_eq!(ids.len(), modules.len());
        let expected_len = if cfg!(feature = "miracast") { 13 } else { 12 };
        assert_eq!(modules.len(), expected_len);
    }

    #[test]
    fn a_duplicate_registration_is_refused_not_shadowing() {
        let mut modules = builtin_modules();
        let before = modules.len();
        assert!(!modules.register(DisplayModule::new()));
        assert_eq!(modules.len(), before);
    }

    #[test]
    fn deep_links_resolve_case_insensitively() {
        let modules = builtin_modules();
        assert_eq!(modules.resolve("Display"), Some(ModuleId::new("display")));
        assert_eq!(modules.resolve(" window-rules "), None);
        assert_eq!(modules.resolve("nonexistent"), None);
    }

    #[test]
    fn every_category_hosts_at_least_one_module() {
        let modules = builtin_modules();
        for category in ModuleCategory::ALL {
            assert!(
                modules.metadata().any(|module| module.category == category),
                "{category:?} would render an empty sidebar group"
            );
        }
    }
}
