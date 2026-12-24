//! One shared source and precedence contract for every portrait consumer.

use std::path::{Path, PathBuf};

use tessera_launch_services::xdg_data_dirs;

/// Ordered portrait candidates shared by lock, shell chrome, and portals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortraitConfig {
    candidates: Vec<PathBuf>,
    selection: Option<PathBuf>,
}

impl PortraitConfig {
    /// Construct an explicit ordered configuration. The first usable source
    /// wins, so embedders can choose policy without changing render code.
    pub fn new(candidates: Vec<PathBuf>) -> Self {
        Self {
            candidates,
            selection: None,
        }
    }

    /// Resolve the canonical Tessera and freedesktop compatibility convention.
    ///
    /// Settings overrides automatic discovery.
    pub fn current() -> Self {
        let home = home_dir();
        let local = std::env::var_os("XDG_DATA_HOME").is_some_and(|p| Path::new(&p).is_absolute())
            || home.is_some();
        let mut config = Self::from_roots(tessera_portrait_dir(), home);
        // XDG lookup may fall through to a system data root. Never write there.
        if !local {
            config.selection = None;
        }
        config
    }

    pub fn candidates(&self) -> &[PathBuf] {
        &self.candidates
    }

    /// Atomically save a normalized PNG without replacing the original files.
    pub fn save_photo(&self, image: &tessera_image::RgbaImage) -> std::io::Result<()> {
        let fitted =
            tessera_image::resize_to_fill(image, 512, 512, tessera_image::Filter::Triangle);
        let bytes = tessera_image::encode_png_rgba(512, 512, fitted.as_raw(), false)
            .map_err(std::io::Error::other)?;
        self.write_selection(&bytes)
    }

    pub fn reset_selection(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.selection_path()?) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn selection_path(&self) -> std::io::Result<&Path> {
        self.selection
            .as_deref()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| std::io::Error::other("no local portrait directory"))
    }

    fn write_selection(&self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let dest = self.selection_path()?;
        let dir = dest
            .parent()
            .ok_or_else(|| std::io::Error::other("invalid portrait directory"))?;
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(dest)?;
        Ok(())
    }

    /// The private selection is always a PNG. Ignore obsolete non-image
    /// preferences without removing any files from the user's data directory.
    pub(super) fn selected_png(&self) -> Option<Vec<u8>> {
        let path = self.selection.as_ref()?;
        if !std::fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        bytes.starts_with(b"\x89PNG\r\n\x1a\n").then_some(bytes)
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.selection.iter().chain(&self.candidates)
    }

    pub(super) fn from_roots(tessera: PathBuf, home: Option<PathBuf>) -> Self {
        let mut candidates = Vec::new();
        for name in ["face.png", "face.jpg", "face.webp", "face"] {
            candidates.push(tessera.join(name));
        }
        if let Some(home) = home {
            candidates.push(home.join(".face"));
            candidates.push(home.join(".face.icon"));
        }
        let selection = Some(tessera.join("selected-portrait"));

        Self {
            candidates,
            selection,
        }
    }
}

fn tessera_portrait_dir() -> PathBuf {
    xdg_data_dirs()
        .into_iter()
        .map(|base| base.join("tessera").join("avatars"))
        .next()
        .unwrap_or_else(|| PathBuf::from(".local/share/tessera/avatars"))
}

fn home_dir() -> Option<PathBuf> {
    home_dir_from(std::env::var_os("HOME"))
}

fn home_dir_from(home: Option<std::ffi::OsString>) -> Option<PathBuf> {
    home.filter(|home| {
        let path = Path::new(home);
        !path.as_os_str().is_empty() && path.is_absolute()
    })
    .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_home_is_not_a_portrait_root() {
        assert!(home_dir_from(Some("relative/home".into())).is_none());
        assert!(home_dir_from(Some("/absolute/home".into())).is_some());
    }
}

#[cfg(test)]
#[test]
fn selection_is_reloaded_without_replacing_existing_portraits() {
    let root = tempfile::tempdir().unwrap();
    let config = PortraitConfig::from_roots(root.path().to_owned(), None);
    let face = root.path().join("face.png");
    std::fs::write(&face, b"existing").unwrap();
    config
        .save_photo(&tessera_image::RgbaImage::new(4, 4))
        .unwrap();
    let path = config.selection_path().unwrap();
    assert_eq!(
        tessera_image::decode_file(path).unwrap().dimensions(),
        (512, 512)
    );
    config.reset_selection().unwrap();
    assert!(!path.exists());
    assert_eq!(std::fs::read(face).unwrap(), b"existing");
}
