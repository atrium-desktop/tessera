//! Resolve theme references only at the configuration I/O boundary.
use super::*;

pub(super) fn path(config: &Path, name: &str) -> PathBuf {
    config.with_file_name("themes").join(format!("{name}.toml"))
}

pub(super) fn resolve(config: &Path, mut cfg: Config) -> Config {
    if let Some(name) = &cfg.appearance.theme {
        if let Some(theme) = tessera_theme::builtin(name) {
            cfg.appearance.resolved_theme = Some(theme);
        } else {
            let file = path(config, name);
            match read_config_text(&file)
                .map_err(|e| e.to_string())
                .and_then(|text| tessera_theme::parse(&text))
            {
                Ok(theme) => cfg.appearance.resolved_theme = Some(theme),
                Err(error) => {
                    cfg.appearance.theme_error = Some(format!("{}: {error}", file.display()))
                }
            }
        }
    }
    cfg
}

impl Config {
    /// Preserve the last usable theme on a failed hot reload. The watcher
    /// continues tracking the requested file, including when it is missing.
    pub fn retain_theme_on_error(&mut self, previous: Option<&Self>) {
        if self.appearance.theme_error.is_some() {
            self.appearance.resolved_theme = previous.and_then(|c| c.appearance.resolved_theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tessera_theme::parse;
    const FOREST: &str = include_str!("../../tessera-theme/themes/forest.toml");
    const OCEAN: &str = include_str!("../../tessera-theme/themes/ocean.toml");

    #[test]
    fn reject_invalid_themes_before_publication() {
        for name in ["", "..", "../forest", "/tmp/test", "a/b", "forest.toml"] {
            assert!(
                Config::parse(&format!("schema_version=2\n[appearance]\ntheme={name:?}")).is_err()
            );
        }
        for invalid in [
            FOREST.replace("#64D9A2", "#a界ab"),
            FOREST.replace("#64D9A2", "#+1+2+3"),
            FOREST.replace("#E4F6EB", "#1B3028"),
            FOREST.replace("foreground", "unknown_color"),
            FOREST.replace("#101C19", "#FFFFFF"),
            FOREST.replace("[light]", "[other]"),
        ] {
            assert!(parse(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn watcher_follows_replacements_and_recovers_from_invalid_edits() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        fs::write(&config, "schema_version=2\n[appearance]\ntheme='forest'").unwrap();
        let mut watcher = ReloadWatcher::at(&config);
        let store = ConfigStore::new(&config);
        assert_eq!(
            store.load().unwrap().unwrap().appearance.resolved_theme,
            Some(parse(FOREST).unwrap())
        );
        fs::write(&config, "schema_version=2\n[appearance]\ntheme='pine'").unwrap();
        assert!(watcher.changed(&config));
        fs::create_dir(dir.path().join("themes")).unwrap();
        let file = path(&config, "pine");
        fs::write(&file, FOREST).unwrap();
        assert!(watcher.changed(&config));
        assert!(!watcher.changed(&config));
        let mut prefs = store.load().unwrap().unwrap().desktop_preferences();
        assert_eq!(prefs.theme.as_deref(), Some("pine"));
        prefs.accent_color = Some(AccentColor::parse_hex("#ABCDEF").unwrap());
        let edit = ConfigEdit::SetDesktopPreferences {
            preferences: prefs.clone(),
        };
        assert_eq!(
            store.preview(edit.clone()).unwrap().desktop_preferences(),
            prefs
        );
        let commit = store.apply_snapshot(edit.clone()).unwrap();
        assert_eq!(commit.config.desktop_preferences(), prefs);
        let mut watcher = commit.watcher;
        assert!(watcher.is_current(&config));
        let original = commit.config;
        fs::write(&file, "invalid").unwrap();
        assert!(!watcher.is_current(&config));
        assert!(watcher.changed(&config));
        let mut broken = store.load().unwrap().unwrap();
        assert!(broken.appearance.theme_error.is_some());
        assert_eq!(broken.desktop_preferences(), prefs);
        broken.retain_theme_on_error(Some(&original));
        assert_eq!(
            broken.appearance.resolved_theme,
            original.appearance.resolved_theme
        );
        assert!(store.preview(edit).is_ok());
        let tmp = dir.path().join("new");
        fs::write(&tmp, OCEAN).unwrap();
        fs::rename(tmp, &file).unwrap();
        assert!(watcher.changed(&config));
        assert_eq!(
            store.load().unwrap().unwrap().appearance.resolved_theme,
            Some(parse(OCEAN).unwrap())
        );
        fs::write(&config, "schema_version=2\n[appearance]\ntheme='missing'").unwrap();
        assert!(watcher.changed(&config));
        assert!(
            store
                .load()
                .unwrap()
                .unwrap()
                .appearance
                .theme_error
                .is_some()
        );
        fs::write(&config, "schema_version=2").unwrap();
        assert!(watcher.changed(&config));
        fs::remove_file(file).unwrap();
        assert!(!watcher.changed(&config));
        assert_eq!(
            store.load().unwrap().unwrap().appearance.resolved_theme,
            None
        );
    }
}
