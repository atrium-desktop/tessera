//! One shared source and precedence contract for every portrait consumer.

use std::path::{Path, PathBuf};

use tessera_launch_services::xdg_data_dirs;

/// One configured portrait candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortraitCandidate {
    Still(PathBuf),
    Vrm {
        model: PathBuf,
        legacy_motion: PathBuf,
    },
}

/// Ordered portrait candidates shared by lock, shell chrome, and portals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortraitConfig {
    candidates: Vec<PortraitCandidate>,
    selection: Option<PathBuf>,
}

impl PortraitConfig {
    /// Construct an explicit ordered configuration. The first usable source
    /// wins, so embedders can choose policy without changing render code.
    pub fn new(candidates: Vec<PortraitCandidate>) -> Self {
        Self {
            candidates,
            selection: None,
        }
    }

    /// Resolve the canonical Tessera and freedesktop compatibility convention.
    ///
    /// The Settings choice takes precedence. Automatic mode tries an optional
    /// debug VRM, canonical stills, `~/.face`, the personal VRM and finally the bundled portrait.
    pub fn current() -> Self {
        let home = home_dir();
        let local = std::env::var_os("XDG_DATA_HOME").is_some_and(|p| Path::new(&p).is_absolute())
            || home.is_some();
        let mut config = Self::from_roots(tessera_portrait_dir(), home, enabled_debug_asset_dir());
        let bundled = xdg_data_dirs()
            .into_iter()
            .map(|base| base.join("tessera/avatars/default"));
        #[cfg(debug_assertions)]
        let bundled = bundled.chain(std::iter::once(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/avatars/default"),
        ));
        let mut bundled = bundled;
        if let Some(dir) = bundled.find(|dir| dir.join("avatar.vrm").is_file()) {
            config.candidates.push(vrm_candidate(dir));
        }
        // XDG lookup may fall through to a system data root. Never write there.
        if !local {
            config.selection = None;
        }
        config
    }

    pub fn candidates(&self) -> &[PortraitCandidate] {
        &self.candidates
    }

    /// A user override lives beside the watched portraits. A single atomic
    /// file is a normalized PNG, a VRM preference or a managed profile key. Never
    /// replace the original face files, ~/.face, or the model.
    pub fn save_photo(&self, image: &tessera_image::RgbaImage) -> std::io::Result<()> {
        let fitted =
            tessera_image::resize_to_fill(image, 512, 512, tessera_image::Filter::Triangle);
        let bytes = tessera_image::encode_png_rgba(512, 512, fitted.as_raw(), false)
            .map_err(std::io::Error::other)?;
        self.write_selection(&bytes)
    }

    pub fn prefer_vrm(&self) -> std::io::Result<()> {
        self.write_selection(b"vrm")
    }

    pub fn reset_selection(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.selection_path()?) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub(super) fn selection_path(&self) -> std::io::Result<&Path> {
        self.selection
            .as_deref()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| std::io::Error::other("no local portrait directory"))
    }

    pub(super) fn write_selection(&self, bytes: &[u8]) -> std::io::Result<()> {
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

    // Resolve again on every watcher notification, including when switching
    // back to automatic discovery in a running shell.
    pub(super) fn ordered(&self) -> std::borrow::Cow<'_, [PortraitCandidate]> {
        match self.preferred() {
            None => std::borrow::Cow::Borrowed(&self.candidates),
            Some(vrm @ PortraitCandidate::Vrm { .. }) => {
                let mut ordered = self.candidates.clone();
                ordered.sort_by_key(|c| matches!(c, PortraitCandidate::Still(_)));
                if !ordered.contains(&vrm) {
                    ordered.insert(0, vrm);
                }
                std::borrow::Cow::Owned(ordered)
            }
            Some(photo) => std::borrow::Cow::Owned(
                std::iter::once(photo)
                    .chain(self.candidates.iter().cloned())
                    .collect(),
            ),
        }
    }

    pub(super) fn preferred(&self) -> Option<PortraitCandidate> {
        let path = self.selection.as_ref()?;
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        if meta.len() == 68
            && let Ok(marker) = std::fs::read_to_string(path)
            && let Some(dir) = super::presentation::managed(path.parent()?, &marker)
        {
            return Some(vrm_candidate(dir));
        }
        if meta.len() == 3 && std::fs::read(path).ok()? == b"vrm" {
            self.candidates
                .iter()
                .find(|c| matches!(c, PortraitCandidate::Vrm { .. }))
                .cloned()
        } else {
            Some(PortraitCandidate::Still(path.clone()))
        }
    }

    pub(crate) fn has_existing_source(&self) -> bool {
        self.preferred().is_some()
            || self.candidates.iter().any(|candidate| match candidate {
                PortraitCandidate::Still(path) => path.is_file(),
                PortraitCandidate::Vrm { model, .. } => model.is_file(),
            })
    }

    pub(super) fn from_roots(
        tessera: PathBuf,
        home: Option<PathBuf>,
        debug: Option<PathBuf>,
    ) -> Self {
        let mut candidates = Vec::new();
        if let Some(debug) = debug {
            candidates.push(vrm_candidate(debug));
        }
        for name in ["face.png", "face.jpg", "face.webp", "face"] {
            candidates.push(PortraitCandidate::Still(tessera.join(name)));
        }
        if let Some(home) = home {
            candidates.push(PortraitCandidate::Still(home.join(".face")));
            candidates.push(PortraitCandidate::Still(home.join(".face.icon")));
        }
        let selection = Some(tessera.join("selected-portrait"));
        candidates.push(vrm_candidate(tessera));
        Self {
            candidates,
            selection,
        }
    }
}

pub(super) fn vrm_candidate(directory: PathBuf) -> PortraitCandidate {
    PortraitCandidate::Vrm {
        model: directory.join("avatar.vrm"),
        legacy_motion: directory.join("avatar.vrma"),
    }
}

fn enabled_debug_asset_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    if let Some(dir) = std::env::var_os("TESSERA_AVATAR_DEBUG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if std::env::var_os("TESSERA_AVATAR_DEBUG_ASSETS").is_some_and(|value| !value.is_empty()) {
        return Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/debug"));
    }
    None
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
    fn normal_precedence_is_shared_stills_then_vrm() {
        let config = PortraitConfig::from_roots(
            PathBuf::from("/data/tessera/avatars"),
            Some(PathBuf::from("/home/test")),
            None,
        );
        assert!(matches!(
            &config.candidates()[0],
            PortraitCandidate::Still(path) if path.ends_with("tessera/avatars/face.png")
        ));
        assert!(matches!(
            config.candidates().last().unwrap(),
            PortraitCandidate::Vrm { model, legacy_motion }
                if model.ends_with("tessera/avatars/avatar.vrm")
                    && legacy_motion.ends_with("tessera/avatars/avatar.vrma")
        ));
    }

    #[test]
    fn debug_vrm_is_an_explicit_first_candidate() {
        let config = PortraitConfig::from_roots(
            PathBuf::from("/data/tessera/avatars"),
            None,
            Some(PathBuf::from("/src/crates/tessera-avatar/assets/debug")),
        );
        assert!(matches!(
            &config.candidates()[0],
            PortraitCandidate::Vrm { model, .. }
                if model.ends_with("crates/tessera-avatar/assets/debug/avatar.vrm")
        ));
    }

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
    let config = PortraitConfig::from_roots(root.path().to_owned(), None, None);
    let face = root.path().join("face.png");
    std::fs::write(&face, b"existing").unwrap();
    config
        .save_photo(&tessera_image::RgbaImage::new(4, 4))
        .unwrap();
    let Some(PortraitCandidate::Still(path)) = config.preferred() else {
        panic!()
    };
    assert_eq!(
        tessera_image::decode_file(path).unwrap().dimensions(),
        (512, 512)
    );
    config.prefer_vrm().unwrap();
    assert!(matches!(
        config.preferred(),
        Some(PortraitCandidate::Vrm { .. })
    ));
    config.reset_selection().unwrap();
    assert!(config.preferred().is_none());
    assert_eq!(std::fs::read(face).unwrap(), b"existing");
}

#[cfg(test)]
#[test]
fn selecting_vrm_keeps_bundled_model_ahead_of_photos() {
    let root = tempfile::tempdir().unwrap();
    let mut config = PortraitConfig::from_roots(root.path().to_owned(), None, None);
    let bundled = vrm_candidate(root.path().join("default"));
    config.candidates.push(bundled.clone());
    config.prefer_vrm().unwrap();
    let ordered = config.ordered();
    assert_eq!(ordered[0], vrm_candidate(root.path().to_owned()));
    assert_eq!(ordered[1], bundled);
    assert!(matches!(ordered[2], PortraitCandidate::Still(_)));
}
