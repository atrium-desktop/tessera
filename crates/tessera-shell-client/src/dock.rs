//! The Dock's persistent state and the catalog projection it reads
//! (ADR-0297): pins, their order and the dock's edge are shell state, seeded
//! once from `[dock]` in the configuration and saved by this process.

use std::path::PathBuf;

use tessera_desktop::app::Entry;
use tessera_desktop::dock::DockPosition;
use tessera_shell::catalog::{
    IconCache, apply_pin_actions, materialize_pins_for_manual_edit, resolve_pinned,
};
use tessera_shell::component::{AppCatalog, PinAction};

use crate::dock_state::DockStateStore;

pub struct DockHost {
    store: DockStateStore,
    path: PathBuf,
}

impl DockHost {
    /// Load the dock state, seeding a first run from the configuration.
    /// A preview session (`TESSERA_PREVIEW`) keeps its state in a scratch
    /// directory so design review never touches the user's pins.
    pub fn load() -> DockHost {
        let config = tessera_config::default_path()
            .and_then(|path| match tessera_config::load(&path) {
                Ok(config) => config,
                Err(error) => {
                    log::warn!("shell: configuration unreadable, using dock defaults: {error}");
                    None
                }
            })
            .map(|config| config.dock)
            .unwrap_or_default();
        let path = if std::env::var_os("TESSERA_PREVIEW").is_some() {
            std::env::temp_dir()
                .join(format!("tessera-shell-preview-{}", std::process::id()))
                .join("dock_state.json")
        } else {
            DockStateStore::default_path()
        };
        let store = DockStateStore::load_or_init(
            &path,
            &config.pinned,
            config.autopopulate,
            config.position,
        );
        DockHost { store, path }
    }

    pub fn position(&self) -> DockPosition {
        self.store.position
    }

    /// The initial catalog pushed before the first asynchronous XDG scan
    /// completes: carries the preloaded built-in textures and the saved dock
    /// edge without resolving configured pins against an empty app list.
    pub fn builtin_catalog(&self, icons: &IconCache) -> AppCatalog {
        AppCatalog {
            apps: Vec::new(),
            pinned: Vec::new(),
            icons: icons.as_icon_set(),
            position: self.store.position,
        }
    }

    /// The catalog the components read, with the dock's pins resolved
    /// against the discovered applications.
    pub fn catalog(&self, apps: &[Entry], icons: &IconCache) -> AppCatalog {
        AppCatalog {
            apps: apps.to_vec(),
            pinned: resolve_pinned(
                apps,
                &icons.map,
                &self.store.pinned,
                self.store.autopopulate,
            ),
            icons: icons.as_icon_set(),
            position: self.store.position,
        }
    }

    /// Apply pin edits from the dock's menus. Returns whether anything
    /// changed.
    pub fn pin(&mut self, apps: &[Entry], icons: &IconCache, actions: &[PinAction]) -> bool {
        if actions.is_empty() {
            return false;
        }
        let materialized = materialize_pins_for_manual_edit(
            apps,
            &icons.map,
            &self.store.pinned,
            self.store.autopopulate,
        );
        let pinned = apply_pin_actions(apps, &materialized, actions);
        self.commit(pinned)
    }

    /// Install the order the user dragged the pins into.
    pub fn reorder(&mut self, pinned: Vec<String>) -> bool {
        self.commit(pinned)
    }

    /// Move the dock to the edge the user dragged it to.
    pub fn move_to(&mut self, position: DockPosition) -> bool {
        if self.store.position == position {
            return false;
        }
        self.store.position = position;
        self.save();
        true
    }

    /// Replace the pins with an explicit list; the user's edit ends any
    /// automatic population.
    fn commit(&mut self, pinned: Vec<String>) -> bool {
        let changed = self.store.pinned != pinned || self.store.autopopulate;
        self.store.pinned = pinned;
        self.store.autopopulate = false;
        if changed {
            self.save();
        }
        changed
    }

    fn save(&self) {
        if let Err(error) = self.store.save_to_path(&self.path) {
            log::warn!(
                "shell: dock state not saved to {}: {error}",
                self.path.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(dir: &std::path::Path) -> DockHost {
        DockHost {
            store: DockStateStore::default(),
            path: dir.join("dock_state.json"),
        }
    }

    fn app(id: &str) -> Entry {
        Entry {
            id: id.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn pin_edits_persist_and_report_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut dock = host(dir.path());
        let apps = vec![app("org.example.Editor.desktop")];
        let icons = IconCache::empty();
        assert!(dock.pin(
            &apps,
            &icons,
            &[PinAction::Pin("org.example.Editor.desktop".into())]
        ));
        assert!(!dock.pin(
            &apps,
            &icons,
            &[PinAction::Pin("org.example.Editor.desktop".into())]
        ));
        let saved = DockStateStore::load_from_path(&dir.path().join("dock_state.json")).unwrap();
        assert_eq!(saved.pinned, vec!["org.example.Editor.desktop"]);
    }

    #[test]
    fn moving_the_dock_keeps_its_pins() {
        let dir = tempfile::tempdir().unwrap();
        let mut dock = host(dir.path());
        assert!(dock.reorder(vec!["a.desktop".into(), "b.desktop".into()]));
        assert!(dock.move_to(DockPosition::Left));
        assert!(!dock.move_to(DockPosition::Left));
        let saved = DockStateStore::load_from_path(&dir.path().join("dock_state.json")).unwrap();
        assert_eq!(saved.position, DockPosition::Left);
        assert_eq!(saved.pinned, vec!["a.desktop", "b.desktop"]);
    }

    #[test]
    fn builtin_catalog_carries_position_without_apps_or_pins() {
        let dir = tempfile::tempdir().unwrap();
        let mut dock = host(dir.path());
        assert!(dock.move_to(DockPosition::Right));
        let icons = IconCache::empty();
        let catalog = dock.builtin_catalog(&icons);
        assert!(catalog.apps.is_empty());
        assert!(catalog.pinned.is_empty());
        assert_eq!(catalog.position, DockPosition::Right);
    }
}
