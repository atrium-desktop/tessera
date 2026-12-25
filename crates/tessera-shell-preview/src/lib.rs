//! Dev-only standalone Wayland preview harness, offline Dark+Light PNG
//! exporter, realistic mock desktop host, and shared chrome test helpers
//! (ADR-0278, ADR-0349).
//!
//! This crate depends only on `tessera-shell` core and is mechanically
//! restricted to `[dev-dependencies]` across the workspace via
//! `cargo xtask check-boundaries`.

pub mod cli;
pub mod controls;
pub mod host;
pub mod png;
pub mod testing;
pub mod window;

use std::path::Path;
use std::process::ExitCode;

use tessera_primitives::input::Mods;
use tessera_wl_client::KeyEvent;

pub use cli::{CliAction, CommonArgs, ExtraFlagOutcome, PreviewMeta, parse_cli};
pub use controls::{Control, ControlEvent};
pub use host::{
    HostState, default_mock_catalog, default_mock_status, default_mock_windows, mock_entry,
};
pub use tessera_primitives::input::Mods as KeyMods;
pub use tessera_wl_client::{KeyEvent as PreviewKeyEvent, Keysym};

/// One self-contained component preview driven by [`run_preview`].
pub trait PreviewApp {
    /// Static metadata (`name`, `app_id`, `title`, default logical window size, extra help text).
    fn meta(&self) -> PreviewMeta;

    /// Mount the production chrome component(s) into `host.shell` and apply
    /// initial preview flags.
    fn mount(&mut self, host: &mut HostState);

    /// Reopen / re-present the component when it has been dismissed or retracted.
    /// Invoked by clicking the empty preview stage, pressing `Space` while
    /// retracted, or clicking the "Reopen" button in the attached Inspector drawer.
    fn reopen(&mut self, _host: &mut HostState) {}

    /// Declarative controls displayed in the attached Inspector drawer,
    /// always synced from live state.
    fn controls(&self, _host: &HostState) -> Vec<Control> {
        Vec::new()
    }

    /// Handle an interaction emitted by one of [`Self::controls`].
    fn apply_control(&mut self, _event: ControlEvent, _host: &mut HostState) {}

    /// Optional per-frame hook called right before `host.shell.prepare_frame(input)`
    /// in both live interactive windows and headless `--png` exports (e.g. `Reel::prepare`).
    fn before_frame(&mut self, _host: &mut HostState, _input: &tessera_shell::Input) {}

    /// Optional component-specific drain after `host.drain_common_actions()`.
    fn drain_actions(&mut self, _host: &mut HostState) {}

    /// Optional preview-specific key handler invoked before forwarding to `Shell`.
    /// Return `true` if handled.
    fn handle_key(&mut self, _event: &KeyEvent, _mods: Mods, _host: &mut HostState) -> bool {
        false
    }

    /// Logical size used for headless `--png` Dark+Light export.
    fn export_size(&self) -> (f32, f32) {
        let (w, h) = self.meta().default_size;
        (w as f32, h as f32)
    }

    /// Number of settle frames before capturing a headless `--png` export.
    fn export_settle_frames(&self) -> usize {
        4
    }

    /// Export a headless Dark+Light HiDPI comparison PNG.
    fn export_png(&mut self, path: &Path, scale: f32) -> Result<(), String> {
        let size = self.export_size();
        let settle = self.export_settle_frames();
        window::export_dark_light_pair_for(self, path, size, scale, settle)
    }
}

/// Standard entry point for a `<name>-preview` Cargo example (ADR-0278).
pub fn run_preview<A: PreviewApp + 'static>(mut app: A, common: CommonArgs) -> ExitCode {
    if let Some(path) = common.png.as_deref() {
        return match app.export_png(path, common.scale) {
            Ok(()) => {
                println!("wrote {}", path.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let meta = app.meta();
    let stage_size = common.size.unwrap_or(meta.default_size);
    let open_inspector = common.open_inspector();

    if common.ready_fd.is_none() {
        eprintln!(
            "{} ({}) — F12: toggle Inspector drawer | Space/Click empty: reopen | Ctrl+T/H/M: theme/contrast/motion | Ctrl+P: export PNG | Ctrl+Q: quit",
            meta.title, meta.app_id
        );
    }

    let cfg = window::RunConfig {
        dark: common.dark,
        high_contrast: common.high_contrast,
        reduced_motion: common.reduced_motion,
        stage_size,
        ready_fd: common.ready_fd,
        open_inspector,
    };

    match window::run(app, cfg) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
