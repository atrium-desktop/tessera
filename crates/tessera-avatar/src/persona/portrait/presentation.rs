//! A model and its animations are staged privately until the user applies them.
use super::{MotionKind, PortraitCandidate, PortraitConfig, VrmCamera};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Binding {
    #[default]
    Automatic,
    Off,
    Clip(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Presentation {
    pub camera: VrmCamera,
    pub idle: Binding,
    pub lock: Binding,
    pub controls: Binding,
}

#[derive(Serialize, Deserialize)]
struct Record {
    name: String,
    presentation: Presentation,
}

fn read_record(dir: &Path) -> Option<Record> {
    let file = fs::File::open(dir.join("presentation.json")).ok()?;
    let mut bytes = Vec::new();
    file.take(65536).read_to_end(&mut bytes).ok()?;
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    record.presentation.camera.validate().ok()?;
    Some(record)
}

#[derive(Clone, Debug)]
pub struct ModelSource {
    pub saved: bool,
    pub name: String,
    pub model: PathBuf,
}

pub(super) fn managed(root: &Path, marker: &str) -> Option<PathBuf> {
    let key = marker.strip_prefix("vrm:")?;
    (key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| root.join("profiles").join(key))
}

impl PortraitConfig {
    pub fn models(&self) -> Vec<ModelSource> {
        let mut models = Vec::new();
        if let Ok(root) = self
            .selection_path()
            .and_then(|p| p.parent().ok_or(io::ErrorKind::NotFound.into()))
            && let Ok(entries) = fs::read_dir(root.join("profiles"))
        {
            for entry in entries.flatten() {
                let dir = entry.path();
                if managed(
                    root,
                    &format!("vrm:{}", entry.file_name().to_string_lossy()),
                )
                .is_some()
                    && let Some(record) = read_record(&dir)
                    && dir.join("avatar.vrm").is_file()
                {
                    models.push(ModelSource {
                        saved: true,
                        name: record.name,
                        model: dir.join("avatar.vrm"),
                    });
                }
            }
            models.sort_by(|a, b| a.name.cmp(&b.name).then(a.model.cmp(&b.model)));
        }
        for item in self.candidates() {
            if let PortraitCandidate::Vrm { model, .. } = item
                && model.is_file()
            {
                let name = if model.ends_with("default/avatar.vrm") {
                    "HairSample_Female"
                } else {
                    "avatar.vrm"
                };
                models.push(ModelSource {
                    saved: false,
                    name: name.into(),
                    model: model.clone(),
                });
            }
        }
        if let Some(PortraitCandidate::Vrm { model, .. }) = self.preferred()
            && let Some(i) = models.iter().position(|m| m.model == model)
        {
            models.swap(0, i);
        } else if let Some(i) = models.iter().position(|m| {
            self.candidates()
                .iter()
                .any(|c| matches!(c,PortraitCandidate::Vrm{model,..} if *model==m.model))
        }) {
            models.swap(0, i);
        }
        models
    }
}

impl Presentation {
    pub(super) fn for_model(model: &Path, camera: VrmCamera) -> Self {
        model
            .parent()
            .and_then(read_record)
            .map(|r| r.presentation)
            .unwrap_or(Self {
                camera,
                ..Default::default()
            })
    }
}

pub struct Draft {
    dir: tempfile::TempDir,
    pub name: String,
    pub presentation: Presentation,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid avatar resource")
}

fn copy_asset(file: &Path, dest: &Path, ext: &str) -> io::Result<()> {
    if !file.is_file()
        || !file
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case(ext))
    {
        return Err(invalid());
    }
    let limit = if ext == "vrm" { 128 << 20 } else { 32 << 20 };
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() < 20
        || bytes.len() as u64 > limit
        || &bytes[..8] != b"glTF\x02\0\0\0"
        || &bytes[16..20] != b"JSON"
        || bytes[8..12] != (bytes.len() as u32).to_le_bytes()
    {
        return Err(invalid());
    }
    let len = u32::from_le_bytes(bytes[12..16].try_into().map_err(|_| invalid())?) as usize;
    let json: serde_json::Value = serde_json::from_slice(
        bytes
            .get(20..)
            .and_then(|chunk| chunk.get(..len))
            .ok_or_else(invalid)?,
    )?;
    let e = &json["extensions"];
    if !(if ext == "vrm" {
        e["VRM"].is_object() || e["VRMC_vrm"].is_object()
    } else {
        e["VRMC_vrm_animation"].is_object()
    }) {
        return Err(invalid());
    }
    fs::create_dir_all(dest.parent().ok_or_else(invalid)?)?;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dest)?
        .write_all(&bytes)
}

impl Draft {
    pub fn open(source: &ModelSource, import: bool) -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = source.model.parent().ok_or_else(invalid)?;
        copy_asset(&source.model, &dir.path().join("avatar.vrm"), "vrm")?;
        let mut draft = Self {
            dir,
            name: source.name.clone(),
            presentation: Presentation::default(),
        };
        if !import {
            draft.presentation = Presentation::for_model(&source.model, VrmCamera::default());
            for (pool, kind) in [("idle", MotionKind::Idle), ("actions", MotionKind::Action)] {
                let path = root.join("motions").join(pool);
                if path.is_dir() {
                    for file in fs::read_dir(path)? {
                        let path = file?.path();
                        if path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("vrma"))
                        {
                            draft.add_motion(&path, kind)?;
                        }
                    }
                }
            }
            let legacy = root.join("avatar.vrma");
            if !draft.dir.path().join("motions").exists() && legacy.is_file() {
                copy_asset(
                    &legacy,
                    &draft.dir.path().join("motions/idle/default.vrma"),
                    "vrma",
                )?;
            }
        }
        Ok(draft)
    }

    pub fn add_motion(&self, path: &Path, kind: MotionKind) -> io::Result<PathBuf> {
        let name = path
            .file_stem()
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty() && s.len() <= 128)
            .ok_or_else(invalid)?;
        let pool = match kind {
            MotionKind::Idle => "idle",
            MotionKind::Action => "actions",
        };
        let dest = self
            .dir
            .path()
            .join("motions")
            .join(pool)
            .join(format!("{name}.vrma"));
        copy_asset(path, &dest, "vrma")?;
        Ok(dest)
    }

    pub fn config(&self) -> PortraitConfig {
        PortraitConfig::new(vec![super::source::vrm_candidate(
            self.dir.path().to_owned(),
        )])
    }

    pub fn save(&self, config: &PortraitConfig) -> io::Result<()> {
        self.presentation.camera.validate().map_err(|_| invalid())?;
        let root = config.selection_path()?.parent().ok_or_else(invalid)?;
        let key = format!(
            "vrm:{:x}",
            Sha256::digest(fs::read(self.dir.path().join("avatar.vrm"))?)
        );
        let dest = managed(root, &key).ok_or_else(invalid)?;
        for rel in ["", "motions/idle", "motions/actions"] {
            let src = self.dir.path().join(rel);
            if !src.is_dir() {
                continue;
            }
            let target = dest.join(rel);
            fs::create_dir_all(&target)?;
            for entry in fs::read_dir(src)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let out = target.join(entry.file_name());
                if out.is_file() {
                    if fs::read(&out)? != fs::read(entry.path())? {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    continue;
                }
                let mut file = tempfile::NamedTempFile::new_in(&target)?;
                io::copy(&mut fs::File::open(entry.path())?, &mut file)?;
                file.as_file().sync_all()?;
                file.persist_noclobber(out)?;
            }
        }
        let mut file = tempfile::NamedTempFile::new_in(&dest)?;
        serde_json::to_writer(
            &mut file,
            &Record {
                name: self.name.clone(),
                presentation: self.presentation.clone(),
            },
        )?;
        file.as_file().sync_all()?;
        file.persist(dest.join("presentation.json"))?;
        config.write_selection(key.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persona::portrait::{Portrait, Trigger};

    fn bundled() -> ModelSource {
        ModelSource {
            saved: false,
            name: "Bundled".into(),
            model: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../data/avatars/default/avatar.vrm"),
        }
    }

    #[test]
    fn invalid_import_never_replaces_the_draft() {
        let draft = Draft::open(&bundled(), false).unwrap();
        let file = draft.dir.path().join("invalid.vrma");
        fs::write(&file, b"invalid").unwrap();
        assert!(draft.add_motion(&file, MotionKind::Idle).is_err());
        assert!(!draft.dir.path().join("motions/idle/invalid.vrma").exists());
        assert!(
            draft
                .add_motion(&bundled().model, MotionKind::Action)
                .is_err()
        );
        assert!(managed(draft.dir.path(), "vrm:../../avatar").is_none());
    }

    #[test]
    #[ignore = "requires Vulkan"]
    fn saved_model_and_bindings_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let config = PortraitConfig::from_roots(root.path().to_owned(), None, None);
        let source = bundled();
        let mut draft = Draft::open(&source, true).unwrap();
        for (role, clip) in [
            (MotionKind::Idle, "idle/breathe.vrma"),
            (MotionKind::Action, "actions/greeting.vrma"),
        ] {
            draft
                .add_motion(
                    &source.model.parent().unwrap().join("motions").join(clip),
                    role,
                )
                .unwrap();
        }
        draft.presentation.camera.yaw = 22.;
        draft.presentation.camera.pitch = 6.;
        draft.presentation.lock = Binding::Off;
        draft.presentation.controls = Binding::Clip("greeting".into());
        draft.presentation.idle = Binding::Clip("breathe".into());
        assert!(config.preferred().is_none());
        draft.save(&config).unwrap();
        let expected = draft.presentation.clone();
        drop(draft);
        let source = config.models().remove(0);
        assert!(source.model.starts_with(root.path()));
        assert_eq!(Draft::open(&source, false).unwrap().presentation, expected);
        let device = optics_gfx::Device::new(true, &[], &[], 1).unwrap();
        let mut avatar = Portrait::load_transactional(&device, &config, VrmCamera::default())
            .unwrap()
            .unwrap();
        assert_eq!(avatar.presentation, expected);
        assert_eq!(avatar.current_motion(), Some("breathe"));
        assert_eq!(avatar.trigger(Trigger::Lock), None);
        assert_eq!(avatar.trigger(Trigger::Controls), Some("greeting"));
        avatar.advance(2.).unwrap();
        assert_eq!(avatar.current_motion(), Some("breathe"));
    }
}
