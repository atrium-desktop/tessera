//! Serialized configuration disk work. The frame owner only polls completions.
use std::{
    os::fd::OwnedFd,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use tessera_config::{Config, ConfigEdit, ConfigStore, ReloadWatcher};

#[derive(Clone, Copy)]
pub(super) enum EditMode {
    Persist,
    Preview,
    Confirm,
}

pub(super) enum ConfigWork {
    Probe,
    Edit { edit: ConfigEdit, mode: EditMode },
}

pub(super) enum ConfigCompletion {
    Reload(Result<Option<Config>, String>),
    Unchanged,
    Edit(Result<PreparedSettings, String>),
}

pub(super) struct PreparedSettings {
    pub config: Config,
    pub durability_warning: Option<String>,
}

/// Transfer the startup baseline to the worker without re-reading the files.
pub(super) struct ConfigSource {
    pub(super) store: ConfigStore,
    pub(super) watcher: ReloadWatcher,
}

pub(super) struct ConfigWorker {
    requests: Option<mpsc::SyncSender<ConfigWork>>,
    completions: mpsc::Receiver<ConfigCompletion>,
    busy: bool,
    next_probe: Instant,
}

impl ConfigWorker {
    pub(super) fn spawn(source: Option<ConfigSource>, wake: Arc<OwnedFd>) -> Self {
        let (requests, jobs) = mpsc::sync_channel(1);
        let (finished, completions) = mpsc::channel();
        let requests = if let Some(ConfigSource { store, mut watcher }) = source {
            match std::thread::Builder::new()
                .name("tessera-config".into())
                .spawn(move || {
                    super::sched::mark_background();
                    while let Ok(job) = jobs.recv() {
                        let completion = match job {
                            ConfigWork::Probe if !watcher.is_current(store.path()) => {
                                let (next, result) = ReloadWatcher::load(store.path());
                                watcher = next;
                                ConfigCompletion::Reload(result.map_err(|error| error.to_string()))
                            }
                            ConfigWork::Probe => ConfigCompletion::Unchanged,
                            ConfigWork::Edit { edit, mode } => ConfigCompletion::Edit(edit_config(
                                &store,
                                &mut watcher,
                                edit,
                                mode,
                            )),
                        };
                        if finished.send(completion).is_err() {
                            return;
                        }
                        super::capture::signal_completion(&wake);
                    }
                }) {
                Ok(_) => Some(requests),
                Err(error) => {
                    log::error!("config: could not start configuration worker: {error}");
                    None
                }
            }
        } else {
            None
        };
        Self {
            requests,
            completions,
            busy: false,
            next_probe: Instant::now(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.busy
    }

    pub(super) fn submit(&mut self, work: ConfigWork) -> Result<(), String> {
        if self.busy {
            return Err("configuration worker is busy".into());
        }
        self.requests
            .as_ref()
            .ok_or_else(|| "no writable configuration path is available".to_owned())?
            .try_send(work)
            .map_err(|error| format!("could not queue configuration work: {error}"))?;
        self.busy = true;
        Ok(())
    }

    pub(super) fn probe_if_due(&mut self) {
        if self.requests.is_some() && !self.busy && Instant::now() >= self.next_probe {
            self.next_probe = Instant::now() + Duration::from_millis(500);
            if let Err(error) = self.submit(ConfigWork::Probe) {
                log::warn!("config: {error}");
            }
        }
    }

    pub(super) fn poll(&mut self) -> Option<ConfigCompletion> {
        if !self.busy {
            return None;
        }
        match self.completions.try_recv() {
            Ok(result) => {
                self.busy = false;
                Some(result)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.busy = false;
                self.requests = None;
                Some(ConfigCompletion::Edit(Err(
                    "configuration worker stopped".into()
                )))
            }
        }
    }
}

fn edit_config(
    store: &ConfigStore,
    watcher: &mut ReloadWatcher,
    edit: ConfigEdit,
    mode: EditMode,
) -> Result<PreparedSettings, String> {
    if !matches!(mode, EditMode::Persist) && !watcher.is_current(store.path()) {
        return Err("display configuration changed on disk".into());
    }
    if let ConfigEdit::SetWallpaper { settings } = &edit {
        use tessera_config::WallpaperMode;
        let check_file = |raw: &str, label: &str| -> Result<(), String> {
            let path = super::configured_asset_path(Some(store.path()), raw);
            if !std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
                return Err(format!(
                    "wallpaper {label} '{}' is not a regular file",
                    path.display()
                ));
            }
            Ok(())
        };
        match settings.mode {
            WallpaperMode::Image | WallpaperMode::Video => {
                if let Some(source) = settings.source.as_deref() {
                    check_file(source, "source")?;
                }
            }
            WallpaperMode::ThreeD => {
                if let Some(source) = settings.source.as_deref()
                    && source != "builtin"
                {
                    check_file(source, "model")?;
                }
                if let Some(background) = settings.background.as_deref() {
                    check_file(background, "background")?;
                }
            }
            WallpaperMode::Parallax => {
                for (index, layer) in settings.layers.iter().enumerate() {
                    check_file(&layer.path, &format!("layer {}", index + 1))?;
                }
            }
        }
    }
    if matches!(mode, EditMode::Preview) {
        let config = store.preview(edit).map_err(|error| error.to_string())?;
        if !watcher.is_current(store.path()) {
            return Err("display configuration changed on disk".into());
        }
        Ok(PreparedSettings {
            config,
            durability_warning: None,
        })
    } else {
        let commit = if matches!(mode, EditMode::Confirm) {
            store.confirm_snapshot(edit, watcher)
        } else {
            store.apply_snapshot(edit)
        }
        .map_err(|error| error.to_string())?;
        *watcher = commit.watcher;
        Ok(PreparedSettings {
            config: commit.config,
            durability_warning: commit.durability.err().map(|error| error.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};
    use tessera_desktop::{output::DisplayTopology, settings::DisplaySettings};

    fn worker(path: std::path::PathBuf) -> (ConfigWorker, Arc<OwnedFd>) {
        start(super::super::load_config(Some(&path)).1.unwrap())
    }

    fn start(source: ConfigSource) -> (ConfigWorker, Arc<OwnedFd>) {
        let raw = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(raw >= 0);
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(raw) });
        (ConfigWorker::spawn(Some(source), Arc::clone(&wake)), wake)
    }

    fn completion(worker: &mut ConfigWorker, wake: &OwnedFd) -> ConfigCompletion {
        let fd = wake.as_raw_fd();
        let mut wait = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut wait, 1, 5000) }, 1);
        let mut signals = 0_u64;
        assert_eq!(
            unsafe { libc::read(fd, (&raw mut signals).cast(), size_of::<u64>()) },
            8
        );
        worker.poll().unwrap()
    }

    #[test]
    fn first_probe_observes_edits_between_startup_and_worker_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (config, source) = super::super::load_config(Some(&path));
        assert!(config.is_none());
        std::fs::write(&path, "schema_version = 2\n[appearance]\ntheme = 'forest'").unwrap();
        let (mut worker, wake) = start(source.unwrap());
        worker.submit(ConfigWork::Probe).unwrap();
        let ConfigCompletion::Reload(Ok(Some(config))) = completion(&mut worker, &wake) else {
            panic!("startup edit was lost");
        };
        assert!(config.appearance.resolved_theme.is_some());
        worker.submit(ConfigWork::Probe).unwrap();
        assert!(matches!(
            completion(&mut worker, &wake),
            ConfigCompletion::Unchanged
        ));
    }

    #[test]
    fn worker_reuses_the_committed_snapshot_and_probes_external_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let (mut worker, wake) = worker(path.clone());
        worker
            .submit(ConfigWork::Edit {
                edit: ConfigEdit::SetDisplayTopology {
                    topology: DisplayTopology::Extend,
                },
                mode: EditMode::Persist,
            })
            .unwrap();
        let ConfigCompletion::Edit(Ok(config)) = completion(&mut worker, &wake) else {
            panic!("expected a validated configuration");
        };
        assert!(config.durability_warning.is_none());
        assert_eq!(config.config.display.topology, DisplayTopology::Extend);
        assert_eq!(
            ConfigStore::new(path.clone())
                .load()
                .unwrap()
                .unwrap()
                .display
                .topology,
            DisplayTopology::Extend
        );
        worker.submit(ConfigWork::Probe).unwrap();
        assert!(matches!(
            completion(&mut worker, &wake),
            ConfigCompletion::Unchanged
        ));

        let replacement = directory.path().join("replacement.toml");
        std::fs::write(
            &replacement,
            "schema_version = 2\n[display]\ntopology = 'mirror'",
        )
        .unwrap();
        std::fs::rename(replacement, path).unwrap();
        worker.submit(ConfigWork::Probe).unwrap();
        let ConfigCompletion::Reload(Ok(Some(config))) = completion(&mut worker, &wake) else {
            panic!("expected an external replacement");
        };
        assert_eq!(config.display.topology, DisplayTopology::Mirror);
    }

    fn display_edit() -> ConfigEdit {
        ConfigEdit::SetOutput {
            settings: DisplaySettings {
                connector: "DP-1".into(),
                role: None,
                mode: None,
                scale: Some(1.5),
                position: None,
                primary: false,
                vrr: None,
                tentative: true,
            },
        }
    }

    #[test]
    fn confirmation_persists_the_display_candidate_and_returns_its_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let (mut worker, wake) = worker(path.clone());
        for mode in [EditMode::Preview, EditMode::Confirm] {
            worker
                .submit(ConfigWork::Edit {
                    edit: display_edit(),
                    mode,
                })
                .unwrap();
            let ConfigCompletion::Edit(Ok(candidate)) = completion(&mut worker, &wake) else {
                panic!("expected a validated display candidate");
            };
            assert!(candidate.durability_warning.is_none());
            assert_eq!(candidate.config.outputs[0].scale, Some(1.5));
            assert_eq!(path.exists(), matches!(mode, EditMode::Confirm));
        }
    }

    #[test]
    fn unconfirmed_preview_never_writes_and_external_change_prevents_confirmation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let (mut worker, wake) = worker(path.clone());
        worker
            .submit(ConfigWork::Edit {
                edit: display_edit(),
                mode: EditMode::Preview,
            })
            .unwrap();
        assert!(matches!(
            completion(&mut worker, &wake),
            ConfigCompletion::Edit(Ok(_))
        ));
        assert!(!path.exists());

        let contents = "schema_version = 2\n# externally created\n";
        std::fs::write(&path, contents).unwrap();
        worker
            .submit(ConfigWork::Edit {
                edit: display_edit(),
                mode: EditMode::Confirm,
            })
            .unwrap();
        assert!(matches!(
            completion(&mut worker, &wake),
            ConfigCompletion::Edit(Err(_))
        ));
        assert_eq!(std::fs::read_to_string(path).unwrap(), contents);
    }

    #[test]
    fn a_special_file_cannot_pin_the_config_worker() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let fifo = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (mut worker, wake) = worker(path);
        worker
            .submit(ConfigWork::Edit {
                edit: ConfigEdit::SetDisplayTopology {
                    topology: DisplayTopology::Extend,
                },
                mode: EditMode::Persist,
            })
            .unwrap();
        assert!(matches!(
            completion(&mut worker, &wake),
            ConfigCompletion::Edit(Err(_))
        ));
    }

    #[test]
    fn pending_storage_work_never_blocks_the_frame_owner() {
        let (requests, jobs) = mpsc::sync_channel(1);
        let (ready, completions) = mpsc::channel();
        let mut worker = ConfigWorker {
            requests: Some(requests),
            completions,
            busy: false,
            next_probe: Instant::now(),
        };
        worker.submit(ConfigWork::Probe).unwrap();
        // A gated worker holds the job without completing it.
        assert!(matches!(jobs.try_recv(), Ok(ConfigWork::Probe)));
        assert!(worker.poll().is_none());
        assert!(worker.submit(ConfigWork::Probe).is_err());
        ready
            .send(ConfigCompletion::Reload(Err("storage unavailable".into())))
            .unwrap();
        assert!(matches!(
            worker.poll(),
            Some(ConfigCompletion::Reload(Err(_)))
        ));
        assert!(!worker.busy());
    }
}
