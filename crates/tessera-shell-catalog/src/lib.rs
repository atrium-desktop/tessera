//! The application catalog shared by every chrome host (ADR-0297): XDG
//! application discovery, icon decoding off the render thread, and the GPU
//! icon cache whose borrowed handles chrome draws from. The compositor and the
//! shell process each own one cache on their own device.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Decoded application-icon textures shared with chrome. `_images` owns the
/// GPU textures; `map` keys raw pointers (borrowed from `_images`) by every
/// `app_id` the entry might run as. The cache must outlive the shell:
/// components hold borrowed handles from the most recently pushed
/// `tessera_shell::component::AppCatalog` (see `tessera_shell::component::IconSet`), so a refreshed cache is
/// swapped in only after the new catalog has been fanned out.
pub struct IconCache {
    pub _images: Vec<optics_gfx::Image>,
    pub map: std::collections::HashMap<String, *mut std::ffi::c_void>,
    pub default_icon: Option<*mut std::ffi::c_void>,
    /// Application textures in `_images` (as opposed to HUD symbols), for the
    /// startup/refresh log line.
    applications: usize,
    /// Themed HUD symbol textures, likewise.
    hud: usize,
}

impl IconCache {
    /// A cache with no textures, to be filled batch by batch.
    pub fn empty() -> Self {
        Self {
            _images: Vec::new(),
            map: std::collections::HashMap::new(),
            default_icon: None,
            applications: 0,
            hud: 0,
        }
    }

    /// Upload `decoded[range]` into this cache.
    ///
    /// One texture per entry, keyed by every id a window might report as
    /// `app_id`. A failed upload is logged once and skipped: the entry then
    /// resolves to [`Self::default_icon`], which is the same fallback chrome
    /// already draws for an application with no icon at all.
    pub fn upload_range(
        &mut self,
        device: &optics_gfx::Device,
        decoded: &[DecodedIcon],
        range: std::ops::Range<usize>,
    ) {
        use std::ffi::c_void;
        for icon in &decoded[range] {
            let uploaded = optics_gfx::Image::from_bytes(
                device,
                icon.width,
                icon.height,
                optics_gfx::Format::Bgra8Unorm,
                &icon.bgra,
            );
            let Ok(img) = uploaded else {
                log::warn!(
                    "icon: upload failed for {:?}: {:?}",
                    icon.keys.first().map(String::as_str).unwrap_or("?"),
                    uploaded.err()
                );
                continue;
            };
            let ptr = img.as_raw() as *mut c_void;
            // The dock resolves both icons and running-window matches through
            // these same keys. HUD symbols overwrite (they refine a generic
            // symbol); application icons let the first key to claim a texture
            // win, so a texture shared by several ids is not double-counted.
            if icon.overwrite {
                for key in &icon.keys {
                    self.map.insert(key.clone(), ptr);
                }
                self.hud += 1;
            } else {
                for key in &icon.keys {
                    self.map.entry(key.clone()).or_insert(ptr);
                }
                self.applications += 1;
            }
            self._images.push(img);
        }
        if self.default_icon.is_none() {
            self.default_icon = self.map.get(DEFAULT_ICON_KEY).copied();
        }
    }

    /// Application textures uploaded so far.
    pub fn application_count(&self) -> usize {
        self.applications
    }

    /// Themed HUD symbol textures uploaded so far.
    pub fn hud_count(&self) -> usize {
        self.hud
    }

    pub fn as_icon_set(&self) -> tessera_shell::component::IconSet {
        tessera_shell::component::IconSet::from_raw_with_default(
            self.map.clone(),
            self.default_icon,
        )
    }
}

/// Fallback icon used for applications and windows without a desktop icon.
pub const DEFAULT_APP_ICON_SVG: &[u8] = include_bytes!("../assets/icons/unknown.svg");
pub const DEFAULT_ICON_KEY: &str = "__tessera_default_app_icon__";

/// Dock application-launcher icon variants for dark and light appearances.
pub const LAUNCHER_ICON_DARK_SVG: &[u8] = include_bytes!("../assets/icons/applications-dark.svg");
pub const LAUNCHER_ICON_LIGHT_SVG: &[u8] = include_bytes!("../assets/icons/applications-light.svg");
pub use tessera_shell::component::{LAUNCHER_ICON_DARK_KEY, LAUNCHER_ICON_LIGHT_KEY};

/// Raster extent for an application icon: the launcher asks for a large logical
/// icon, so it scales with the output while the texture stays bounded.
///
/// `tessera-assets` owns the decode and the premultiplied-BGRA layout; this is
/// only the compositor's size policy.
pub fn icon_raster_extent(icon_scale: u32) -> u32 {
    tessera_launch_services::DEFAULT_ICON_SIZE
        .saturating_mul(icon_scale.max(1))
        .clamp(1, 512)
}
pub const HUD_SYMBOLIC_ICON_NAMES: &[&str] = &[
    "audio-volume-muted-symbolic",
    "audio-volume-low-symbolic",
    "audio-volume-medium-symbolic",
    "audio-volume-high-symbolic",
    "network-wireless-signal-excellent-symbolic",
    "network-wired-symbolic",
    "network-offline-symbolic",
    "bluetooth-symbolic",
    "bluetooth-active-symbolic",
    "bluetooth-disabled-symbolic",
    "preferences-system-notifications-symbolic",
    "preferences-system-symbolic",
    "window-close-symbolic",
    "application-x-executable-symbolic",
];

/// Choose the raster scale from the compositor's effective output geometry.
/// The backend scale is only a fallback: direct-display `[[output]]` policy
/// can override it without changing the physical backend's native value.
pub fn effective_icon_scale(output_scale: Option<f32>, backend_scale: f32) -> u32 {
    let scale = output_scale
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .or_else(|| (backend_scale.is_finite() && backend_scale > 0.0).then_some(backend_scale))
        .unwrap_or(1.0);
    scale.ceil().max(1.0) as u32
}

/// Enumerate XDG applications.
///
/// First-party external applications use the same installed metadata path as
/// every other client. Development tooling stages that layout under `target/`
/// instead of synthesizing compositor-only external entries.
pub fn application_catalog(icon_theme: &str, icon_scale: u32) -> Vec<tessera_desktop::app::Entry> {
    tessera_launch_services::enumerate_with_theme_and_scale(icon_theme, icon_scale.max(1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconFileStamp {
    len: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    device: u64,
    inode: u64,
}

/// Snapshot only icons the catalog actually uses. Metadata follows symlinks,
/// so a Flatpak `current/active` update is noticed even when the exported icon
/// path itself remains unchanged.
pub fn snapshot_icons(
    apps: &[tessera_desktop::app::Entry],
) -> std::collections::BTreeMap<std::path::PathBuf, Option<IconFileStamp>> {
    use std::os::unix::fs::MetadataExt;

    let mut snapshot = std::collections::BTreeMap::new();
    for path in apps.iter().filter_map(|entry| entry.icon_path.as_ref()) {
        snapshot.entry(path.clone()).or_insert_with(|| {
            std::fs::metadata(path).ok().map(|metadata| IconFileStamp {
                len: metadata.len(),
                modified_seconds: metadata.mtime(),
                modified_nanoseconds: metadata.mtime_nsec(),
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        });
    }
    snapshot
}

/// Maximum number of apps selected when automatic population is explicitly
/// enabled for an empty pin list.
pub const AUTOPOPULATE_MAX: usize = 12;

/// Resolve the dock's pinned entries. When `pinned` names apps, each name is
/// resolved against the enumerated entries by id / desktop-stem / WM class /
/// icon name (case-insensitive), in the order given; unresolved names are
/// logged and skipped. When `pinned` is empty and `autopopulate` is set, the
/// first [`AUTOPOPULATE_MAX`] apps that have a decoded icon are pinned
/// automatically; with `autopopulate` off, an empty list stays empty (the
/// user's manual "no pins" choice).
pub fn resolve_pinned(
    apps: &[tessera_desktop::app::Entry],
    icons: &std::collections::HashMap<String, *mut std::ffi::c_void>,
    pinned: &[String],
    autopopulate: bool,
) -> Vec<tessera_desktop::app::Entry> {
    if pinned.is_empty() {
        if !autopopulate {
            return Vec::new();
        }
        return apps
            .iter()
            .filter(|e| e.match_keys().iter().any(|k| icons.contains_key(k)))
            .take(AUTOPOPULATE_MAX)
            .cloned()
            .collect();
    }
    let mut out = Vec::with_capacity(pinned.len());
    for name in pinned {
        match apps
            .iter()
            .find(|entry| entry_matches_pin_name(entry, name))
        {
            Some(e) => out.push(e.clone()),
            None => log::warn!("dock: pinned app '{name}' not found among enumerated entries"),
        }
    }
    out
}

/// Match every configuration spelling accepted for a persistent pin. The full
/// desktop-file id is a configuration identity, while `Entry::match_keys`
/// covers the extensionless id and runtime aliases used by windows and icons.
fn entry_matches_pin_name(entry: &tessera_desktop::app::Entry, name: &str) -> bool {
    entry.matches_persistent_id(name) || entry.match_keys().contains(&name.to_ascii_lowercase())
}

fn canonical_pins(pinned: &[String]) -> Vec<String> {
    let mut canonical = Vec::with_capacity(pinned.len());
    for id in pinned {
        if !canonical.iter().any(|existing| existing == id) {
            canonical.push(id.clone());
        }
    }
    canonical
}

/// Apply explicit pin mutations to a configured list. Actions are idempotent:
/// pinning an existing application or unpinning an absent one is a no-op.
/// Application identity uses the same aliases as [`resolve_pinned`].
pub fn apply_pin_actions(
    apps: &[tessera_desktop::app::Entry],
    pinned: &[String],
    actions: &[tessera_shell::component::PinAction],
) -> Vec<String> {
    let mut out = canonical_pins(pinned);
    for action in actions {
        let id = match action {
            tessera_shell::component::PinAction::Pin(id)
            | tessera_shell::component::PinAction::Unpin(id) => id,
        };
        let Some(entry) = apps.iter().find(|entry| entry.id == *id) else {
            continue;
        };
        let matches = |name: &String| entry_matches_pin_name(entry, name);
        match action {
            tessera_shell::component::PinAction::Pin(_) if !out.iter().any(matches) => {
                out.push(entry.id.clone());
            }
            tessera_shell::component::PinAction::Unpin(_) => out.retain(|name| !matches(name)),
            tessera_shell::component::PinAction::Pin(_) => {}
        }
    }
    out
}

/// Convert an opt-in automatic selection into a concrete list before its first
/// manual edit. This preserves every other visible tile when one automatic
/// tile is removed and permanently hands control to the user.
pub fn materialize_pins_for_manual_edit(
    apps: &[tessera_desktop::app::Entry],
    icons: &std::collections::HashMap<String, *mut std::ffi::c_void>,
    pinned: &[String],
    autopopulate: bool,
) -> Vec<String> {
    if pinned.is_empty() && autopopulate {
        return resolve_pinned(apps, icons, pinned, true)
            .into_iter()
            .map(|entry| entry.id)
            .collect();
    }
    canonical_pins(pinned)
}

/// One icon decoded to GPU-ready BGRA8 pixels. Produced off the frame loop
/// (icon decoding reads files and compiles SVGs — far too slow for the main
/// thread); the main loop only uploads the pixels as gfx textures.
pub struct DecodedIcon {
    /// Every map key the texture is inserted under. For applications these
    /// are the ids a window might report as `app_id` (StartupWMClass, the
    /// desktop-id stem, and the icon name, all lowercased); for HUD symbols
    /// the `tessera-hud:*` keys.
    pub keys: Vec<String>,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// HUD symbols overwrite existing keys; application icons let the first
    /// key to claim a texture win so a texture is never double-counted.
    pub overwrite: bool,
}

/// Decode one asset for the icon cache.
///
/// `tessera-assets` owns the format dispatch, premultiplication and channel
/// order. A broken icon is a logged fallback, never a failed scan.
fn decode_asset(path: &std::path::Path, extent: u32) -> Option<tessera_assets::RasterImage> {
    tessera_assets::decode_file(path, extent)
        .inspect_err(|error| log::debug!("icon: {} did not decode: {error}", path.display()))
        .ok()
}

/// Decode the embedded built-in icons (default unknown-application icon and
/// light/dark application-launcher variants) into premultiplied BGRA8 pixels.
///
/// Pure in-memory decode with no filesystem scan, suitable for seeding the
/// initial icon cache before the background XDG catalog scan completes.
pub fn decode_builtin_icons(icon_scale: u32) -> Vec<DecodedIcon> {
    let mut decoded = Vec::with_capacity(3);
    let extent = icon_raster_extent(icon_scale);

    // Default application fallback icon rasterized from the embedded vector asset
    // at the target extent so HiDPI and magnified Dock tiles stay crisp.
    match tessera_assets::VectorDocument::parse(DEFAULT_APP_ICON_SVG)
        .and_then(|document| document.rasterize(extent))
    {
        Ok(default) => {
            decoded.push(DecodedIcon {
                keys: vec![
                    DEFAULT_ICON_KEY.to_string(),
                    "application-x-executable".to_string(),
                    "unknown".to_string(),
                ],
                width: default.width(),
                height: default.height(),
                bgra: default.into_bgra(),
                overwrite: false,
            });
        }
        Err(error) => {
            log::warn!("icon: the embedded default icon did not decode: {error}");
        }
    }

    // Dock application-launcher icons for dark and light appearances.
    for (key, svg_bytes) in [
        (LAUNCHER_ICON_DARK_KEY, LAUNCHER_ICON_DARK_SVG),
        (LAUNCHER_ICON_LIGHT_KEY, LAUNCHER_ICON_LIGHT_SVG),
    ] {
        match tessera_assets::VectorDocument::parse(svg_bytes)
            .and_then(|document| document.rasterize(extent))
        {
            Ok(raster) => decoded.push(DecodedIcon {
                keys: vec![key.to_string()],
                width: raster.width(),
                height: raster.height(),
                bgra: raster.into_bgra(),
                overwrite: false,
            }),
            Err(error) => {
                log::warn!("icon: embedded launcher icon {key:?} did not decode: {error}");
            }
        }
    }

    decoded
}

/// Upload the embedded built-in icons into a fresh [`IconCache`].
///
/// Called at startup before the first frame so the Dock's Applications tile and
/// unknown-application fallback render with their canonical textures from frame
/// one, before the asynchronous XDG scan finishes.
pub fn build_builtin_icon_cache(device: &optics_gfx::Device, icon_scale: u32) -> IconCache {
    let decoded = decode_builtin_icons(icon_scale);
    let mut cache = IconCache::empty();
    cache.upload_range(device, &decoded, 0..decoded.len());
    cache
}

/// Decode every application and HUD icon into premultiplied BGRA8 pixels. Runs on
/// the app-scan worker thread: no GPU work, only file I/O and in-process vector
/// compilation.
pub fn decode_icons(
    apps: &[tessera_desktop::app::Entry],
    icon_theme: &str,
    icon_scale: u32,
) -> Vec<DecodedIcon> {
    decode_icons_until(apps, icon_theme, icon_scale, &AtomicBool::new(false))
}

fn decode_icons_until(
    apps: &[tessera_desktop::app::Entry],
    icon_theme: &str,
    icon_scale: u32,
    stopping: &AtomicBool,
) -> Vec<DecodedIcon> {
    let mut decoded = decode_builtin_icons(icon_scale);
    let extent = icon_raster_extent(icon_scale);

    for entry in apps {
        if stopping.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let Some(path) = &entry.icon_path else {
            continue;
        };
        let Some(raster) = decode_asset(path, extent) else {
            continue;
        };
        decoded.push(DecodedIcon {
            keys: entry.match_keys(),
            width: raster.width(),
            height: raster.height(),
            bgra: raster.into_bgra(),
            overwrite: false,
        });
    }

    // HUD status assets come from the same icon theme as applications. Vectors
    // are rasterized at output scale (and subsequently sampled down by optics-ui),
    // avoiding the coarse single-pixel strokes of compositor glyphs while
    // retaining the host theme's silhouettes and proportions.
    let mut symbolic_names: Vec<String> = HUD_SYMBOLIC_ICON_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    for level in (0..=100).step_by(10) {
        symbolic_names.push(format!("battery-level-{level}-symbolic"));
        symbolic_names.push(format!("battery-level-{level}-charging-symbolic"));
    }
    for name in symbolic_names {
        if stopping.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let Some(path) = tessera_launch_services::resolve_icon_scaled(
            &name,
            Some(icon_theme),
            &[],
            24,
            icon_scale.max(1),
        ) else {
            log::debug!("hud icon: '{name}' was not found in theme '{icon_theme}'");
            continue;
        };
        let Some(mut raster) = decode_asset(&path, extent) else {
            continue;
        };
        // Symbolic themes commonly encode a dark CSS foreground intended for
        // toolkit recolouring. The compositor has no GTK style context, so
        // apply the HUD's light foreground while preserving coverage.
        raster.recolour_symbolic([246, 246, 248]);
        decoded.push(DecodedIcon {
            keys: vec![format!("tessera-hud:{name}")],
            width: raster.width(),
            height: raster.height(),
            bgra: raster.into_bgra(),
            overwrite: true,
        });
    }
    decoded
}

/// Upload one batch of an icon set into a cache under construction.
///
/// GPU work only: every range passed here was already decoded on the worker
/// thread. The result is private to the caller until the whole set exists, so
/// the live cache is never left holding a freed handle.
pub fn build_icon_cache(device: &optics_gfx::Device, decoded: &[DecodedIcon]) -> IconCache {
    let mut cache = IconCache::empty();
    cache.upload_range(device, decoded, 0..decoded.len());
    log::info!(
        "icons: {} application texture(s), {} themed HUD symbol(s)",
        cache.application_count(),
        cache.hud_count()
    );
    cache
}

/// The icon-file stamps a catalog was decoded from, keyed by path.
pub type IconSnapshot = std::collections::BTreeMap<std::path::PathBuf, Option<IconFileStamp>>;

/// What to scan: the icon theme and the integer raster scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRequest {
    pub icon_theme: String,
    pub scale: u32,
}

/// One scan whose applications, icon files, theme or scale differ from the
/// previous result, with its icons already decoded.
pub struct ScanResult {
    pub icon_theme: String,
    pub scale: u32,
    pub apps: Vec<tessera_desktop::app::Entry>,
    pub snapshot: IconSnapshot,
    pub decoded: Vec<DecodedIcon>,
}

/// A worker thread that enumerates applications and decodes their icons off
/// the render thread, reporting a result only when something changed.
pub struct Scanner {
    requests: Option<std::sync::mpsc::Sender<ScanRequest>>,
    stopping: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    results: std::sync::mpsc::Receiver<ScanResult>,
}

impl Drop for Scanner {
    fn drop(&mut self) {
        // Native SVG rasterization must finish before process exit runs
        // Cairo/Pixman destructors. Wake an idle worker and cancel queued work.
        self.stopping.store(true, Ordering::Relaxed);
        drop(self.requests.take());
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            log::warn!("application scanner terminated unexpectedly");
        }
    }
}

impl Scanner {
    /// Start the worker. `on_start` runs first on the worker thread (thread
    /// placement, priority); `wake` runs after each result is queued, so an
    /// idle render loop learns about it.
    pub fn spawn(
        on_start: impl FnOnce() + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<Scanner> {
        let (requests, inbox) = std::sync::mpsc::channel::<ScanRequest>();
        let (results_tx, results) = std::sync::mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let worker = std::thread::Builder::new()
            .name("tessera-app-scan".into())
            .spawn(move || {
                on_start();
                let mut last: Option<(
                    ScanRequest,
                    Vec<tessera_desktop::app::Entry>,
                    IconSnapshot,
                )> = None;
                while let Ok(mut request) = inbox.recv() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // Only the newest request matters.
                    request = inbox.try_iter().last().unwrap_or(request);
                    let apps = application_catalog(&request.icon_theme, request.scale);
                    let snapshot = snapshot_icons(&apps);
                    if last
                        .as_ref()
                        .is_some_and(|(previous, previous_apps, previous_snapshot)| {
                            *previous == request
                                && *previous_apps == apps
                                && *previous_snapshot == snapshot
                        })
                    {
                        continue;
                    }
                    let decoded =
                        decode_icons_until(&apps, &request.icon_theme, request.scale, &stop);
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    last = Some((request.clone(), apps.clone(), snapshot.clone()));
                    let result = ScanResult {
                        icon_theme: request.icon_theme,
                        scale: request.scale,
                        apps,
                        snapshot,
                        decoded,
                    };
                    if results_tx.send(result).is_err() {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Scanner {
            requests: Some(requests),
            results,
            stopping,
            worker: Some(worker),
        })
    }

    /// Ask for a scan. Unchanged results are not reported.
    pub fn request(&self, request: ScanRequest) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(request);
        }
    }

    /// The next changed result, if one is ready.
    pub fn try_result(&self) -> Option<ScanResult> {
        self.results.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_scanner_waits_for_worker_exit() {
        // The wake closure owns the last sender for the lifetime of the worker.
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let scanner = Scanner::spawn(
            || {},
            move || {
                let _ = &sender;
            },
        )
        .unwrap();
        scanner.request(ScanRequest {
            icon_theme: "default".into(),
            scale: 1,
        });
        drop(scanner);
        assert_eq!(
            receiver.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
    }

    fn app(id: &str) -> tessera_desktop::app::Entry {
        tessera_desktop::app::Entry {
            id: id.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn unpinning_an_absent_app_does_not_pin_it() {
        let apps = vec![app("org.example.Editor.desktop")];
        let pinned = apply_pin_actions(
            &apps,
            &[],
            &[tessera_shell::component::PinAction::Unpin(
                "org.example.Editor.desktop".into(),
            )],
        );
        assert!(pinned.is_empty());
    }

    #[test]
    fn configured_full_desktop_id_resolves() {
        let apps = vec![app("org.example.Editor.desktop")];
        let resolved = resolve_pinned(
            &apps,
            &std::collections::HashMap::new(),
            &["org.example.Editor.desktop".into()],
            false,
        );
        assert_eq!(resolved, apps);
    }

    #[test]
    fn pin_actions_are_idempotent_and_match_application_aliases() {
        let mut editor = app("org.example.Editor.desktop");
        editor.startup_wm_class = Some("ExampleEditor".into());
        let apps = vec![editor];

        let pinned = apply_pin_actions(
            &apps,
            &["exampleeditor".into()],
            &[tessera_shell::component::PinAction::Pin(
                "org.example.Editor.desktop".into(),
            )],
        );
        assert_eq!(pinned, vec!["exampleeditor"]);

        let pinned = apply_pin_actions(
            &apps,
            &pinned,
            &[tessera_shell::component::PinAction::Unpin(
                "org.example.Editor.desktop".into(),
            )],
        );
        assert!(pinned.is_empty());
    }

    #[test]
    fn first_manual_edit_preserves_other_opt_in_automatic_pins() {
        let apps = vec![
            app("org.example.Editor.desktop"),
            app("org.example.Terminal.desktop"),
        ];
        let mut icons = std::collections::HashMap::new();
        icons.insert("org.example.editor".into(), std::ptr::dangling_mut());
        icons.insert("org.example.terminal".into(), std::ptr::dangling_mut());

        let materialized = materialize_pins_for_manual_edit(&apps, &icons, &[], true);
        let pinned = apply_pin_actions(
            &apps,
            &materialized,
            &[tessera_shell::component::PinAction::Unpin(
                "org.example.Editor.desktop".into(),
            )],
        );
        assert_eq!(pinned, vec!["org.example.Terminal.desktop"]);
    }

    #[test]
    fn default_app_icon_svg_rasterizes_cleanly_at_any_scale() {
        for extent in [48, 128, 256] {
            let raster = tessera_assets::VectorDocument::parse(DEFAULT_APP_ICON_SVG)
                .expect("default icon SVG parses")
                .rasterize(extent)
                .expect("default icon SVG rasterizes");
            assert_eq!((raster.width(), raster.height()), (extent, extent));
            assert_eq!(raster.as_bgra().len(), (extent * extent * 4) as usize);
            assert_eq!(raster.as_bgra()[3], 0, "outer corner must stay transparent");
            let center = ((extent / 2) * extent + (extent / 2)) as usize * 4;
            assert_eq!(
                raster.as_bgra()[center + 3],
                255,
                "cube center must be opaque at {extent}px"
            );
        }
    }

    #[test]
    fn launcher_icons_decode_for_dark_and_light_modes() {
        let dark = tessera_assets::VectorDocument::parse(LAUNCHER_ICON_DARK_SVG)
            .expect("dark launcher icon parses")
            .rasterize(64)
            .expect("dark launcher icon rasterizes");
        let light = tessera_assets::VectorDocument::parse(LAUNCHER_ICON_LIGHT_SVG)
            .expect("light launcher icon parses")
            .rasterize(64)
            .expect("light launcher icon rasterizes");
        assert_eq!((dark.width(), dark.height()), (64, 64));
        assert_eq!((light.width(), light.height()), (64, 64));

        // Outer canvas corners must be transparent (original square background removed).
        assert_eq!(
            dark.as_bgra()[3],
            0,
            "dark icon top-left corner transparent"
        );
        assert_eq!(
            light.as_bgra()[3],
            0,
            "light icon top-left corner transparent"
        );

        // Sample the upper squircle body above the search bar (x=32, y=8):
        // dark variant must be dark graphite, light variant must be bright white.
        let sample = (8 * 64 + 32) * 4;
        let dark_body = &dark.as_bgra()[sample..sample + 4];
        let light_body = &light.as_bgra()[sample..sample + 4];
        assert_eq!(dark_body[3], 255, "dark squircle body is opaque");
        assert_eq!(light_body[3], 255, "light squircle body is opaque");
        assert!(
            dark_body[2] < 100 && light_body[2] > 220,
            "expected dark body ({dark_body:?}) vs light body ({light_body:?})"
        );

        // Verify the full `decode_icons` pipeline emits both launcher variants
        // under their canonical keys at the scaled raster extent.
        let decoded = decode_icons(&[], "__tessera_test_no_theme__", 1);
        let extent = icon_raster_extent(1);
        for key in [LAUNCHER_ICON_DARK_KEY, LAUNCHER_ICON_LIGHT_KEY] {
            let icon = decoded
                .iter()
                .find(|icon| icon.keys.iter().any(|k| k == key))
                .unwrap_or_else(|| panic!("decode_icons missing {key}"));
            assert_eq!((icon.width, icon.height), (extent, extent));
            assert_eq!(icon.bgra.len(), (extent * extent * 4) as usize);
        }
    }

    #[test]
    fn every_resolved_icon_extension_has_a_decoder() {
        // The resolver may only return files the decoder can paint. XPM was
        // advertised once with no decoder behind it, so the asset silently
        // disappeared (ADR-0222 `[INV-ASSET-06]`, ADR-0233).
        for extension in tessera_launch_services::ICON_EXTENSIONS {
            assert!(
                tessera_assets::supports_extension(extension),
                "resolver advertises {extension} with no decoder"
            );
        }
    }

    #[test]
    fn builtin_icons_include_default_and_launcher_variants() {
        let decoded = decode_builtin_icons(1);
        let extent = icon_raster_extent(1);
        for key in [
            DEFAULT_ICON_KEY,
            LAUNCHER_ICON_DARK_KEY,
            LAUNCHER_ICON_LIGHT_KEY,
        ] {
            let icon = decoded
                .iter()
                .find(|icon| icon.keys.iter().any(|k| k == key))
                .unwrap_or_else(|| panic!("decode_builtin_icons missing {key}"));
            assert_eq!((icon.width, icon.height), (extent, extent));
            assert_eq!(icon.bgra.len(), (extent * extent * 4) as usize);
        }
    }

    #[test]
    fn icon_extent_scales_with_the_output_and_stays_bounded() {
        assert_eq!(icon_raster_extent(1), 128);
        assert_eq!(icon_raster_extent(2), 256);
        assert_eq!(icon_raster_extent(9), 512);
    }
}
