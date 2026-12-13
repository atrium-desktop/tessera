//! End-to-end desktop entry discovery with private XDG trees.
use std::fs;
use std::path::{Path, PathBuf};
use tessera_launch_services::{
    enumerate_in, expand_exec, expand_exec_tokens, resolve_icon, xdg_data_dirs,
};
use tessera_test_support::env::EnvGuard;

fn desktop(root: &Path, id: &str, fields: &str) -> PathBuf {
    let dir = root.join("applications");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{id}.desktop"));
    fs::write(
        &file,
        format!("[Desktop Entry]\nType=Application\nName={id}\nExec=probe %F\n{fields}\n"),
    )
    .unwrap();
    file
}

fn icon(root: &Path, size: u32) -> PathBuf {
    let theme = root.join("icons/hicolor");
    let dir = theme.join(format!("{size}x{size}/apps"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(theme.join("index.theme"), "[Icon Theme]\nName=Fixture\nDirectories=16x16/apps,48x48/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n\n[48x48/apps]\nSize=48\nType=Fixed\n").unwrap();
    let path = dir.join("tessera-fixture.svg");
    fs::write(
        &path,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"/>"#,
    )
    .unwrap();
    path
}

#[test]
fn enumerates_only_visible_entries_and_prefers_user_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let user = tmp.path().join("user");
    let system = tmp.path().join("system");
    desktop(&user, "Editor", "StartupWMClass=UserEditor");
    desktop(&system, "Editor", "StartupWMClass=SystemEditor");
    desktop(&system, "Hidden", "NoDisplay=true");
    desktop(&system, "Viewer", "");
    let apps = enumerate_in(&[user, system]);
    assert_eq!(
        apps.iter().map(|app| app.id.as_str()).collect::<Vec<_>>(),
        ["Editor.desktop", "Viewer.desktop"]
    );
    assert_eq!(apps[0].startup_wm_class.as_deref(), Some("UserEditor"));
    assert!(
        apps.iter()
            .all(|app| !app.no_display && !app.name.is_empty() && app.exec.is_some())
    );
}

#[test]
fn terminal_flag_categories_and_icon_survive_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = EnvGuard::set("XDG_DATA_HOME", tmp.path());
    let image = icon(tmp.path(), 48);
    desktop(
        tmp.path(),
        "Monitor",
        "Terminal=true\nCategories=System;Monitor;\nIcon=tessera-fixture",
    );
    desktop(tmp.path(), "Viewer", "");
    let apps = enumerate_in(&[tmp.path().to_owned()]);
    assert_eq!(apps.len(), 2);
    assert!(apps[0].terminal);
    assert!(apps[0].categories.iter().any(|c| c == "Monitor"));
    assert_eq!(apps[0].icon_path.as_ref(), Some(&image));
    assert!(!apps[1].terminal);
    assert_eq!(apps[1].exec.as_deref(), Some("probe %F"));
}

#[test]
fn desktop_id_is_case_sensitive() {
    let tmp = tempfile::tempdir().unwrap();
    desktop(tmp.path(), "Viewer", "StartupWMClass=Viewer");
    desktop(tmp.path(), "viewer", "");
    let apps = enumerate_in(&[tmp.path().to_owned()]);
    assert_eq!(apps.len(), 2);
    let upper = apps.iter().find(|app| app.id == "Viewer.desktop").unwrap();
    assert_eq!(upper.startup_wm_class.as_deref(), Some("Viewer"));
    assert!(apps.iter().any(|app| app.id == "viewer.desktop"));
}

#[test]
fn icon_resolution_uses_hicolor() {
    let tmp = tempfile::tempdir().unwrap();
    let image = icon(tmp.path(), 48);
    assert_eq!(
        resolve_icon(
            "tessera-fixture",
            Some("MissingTheme"),
            &[tmp.path().join("icons")],
            48
        ),
        Some(image)
    );
}

#[test]
fn icon_resolution_picks_closest_size() {
    let tmp = tempfile::tempdir().unwrap();
    icon(tmp.path(), 16);
    let image = icon(tmp.path(), 48);
    assert_eq!(
        resolve_icon("tessera-fixture", None, &[tmp.path().join("icons")], 44),
        Some(image)
    );
}

#[test]
fn data_dirs_precedence_keeps_user_first() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = EnvGuard::set("XDG_DATA_HOME", tmp.path());
    let dirs = xdg_data_dirs();
    assert_eq!(dirs.first().unwrap(), tmp.path());
    assert!(dirs.iter().all(|dir| dir.is_absolute()));
    assert_eq!(
        dirs.iter().collect::<std::collections::HashSet<_>>().len(),
        dirs.len()
    );
}

#[test]
fn exported_desktop_symlinks_are_discoverable() {
    let tmp = tempfile::tempdir().unwrap();
    let source = desktop(tmp.path(), "Original", "");
    let export = tmp.path().join("exports/share");
    fs::create_dir_all(export.join("applications")).unwrap();
    std::os::unix::fs::symlink(source, export.join("applications/Export.desktop")).unwrap();
    let apps = enumerate_in(&[export]);
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].id, "Export.desktop");
    assert_eq!(apps[0].name, "Original");
}

#[test]
fn expand_exec_preserves_argument_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    desktop(tmp.path(), "Viewer", "");
    let apps = enumerate_in(&[tmp.path().to_owned()]);
    let exec = apps[0].exec.as_deref().unwrap();
    let files = ["a b".to_owned(), "c".to_owned()];
    assert_eq!(
        expand_exec_tokens(exec, &files, None, None, None),
        ["probe", "a b", "c"]
    );
    assert_eq!(expand_exec(exec, &files, None, None, None), "probe 'a b' c");
}
