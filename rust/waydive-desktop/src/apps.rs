//! Installed applications, open windows and user folders, read from the
//! system (files only, nothing on the desktop is touched).

use std::path::PathBuf;
use waydive_core::controller::WindowInfo;
use waydive_core::find::{parse_desktop, parse_user_dirs, App};

/// D-Bus object path of an application id (`org.kde.dolphin` -> `/org/kde/dolphin`).
pub fn app_object_path(id: &str) -> String {
    format!("/{}", id.replace('.', "/").replace('-', "_"))
}

/// If the app already runs and owns its D-Bus name, ask it to show itself
/// (`org.freedesktop.Application.Activate`, what a click on its tray icon
/// does). `Ok(false)`: not running or no such interface, start it normally.
pub fn dbus_activate(run: &mut crate::kwin::Runner, id: &str) -> Result<bool, String> {
    let owned = run(&["busctl", "--user", "call", "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", "s", id])?;
    if owned.trim() != "b true" {
        return Ok(false);
    }
    let path = app_object_path(id);
    Ok(run(&["busctl", "--user", "call", id, &path, "org.freedesktop.Application", "Activate", "a{sv}", "0"]).is_ok())
}

/// Windows worth listing to a model: titled, not the shell itself.
pub fn is_app_window(w: &WindowInfo) -> bool {
    let c = w.wm_class.to_lowercase();
    !w.title.trim().is_empty() && !["plasmashell", "org.kde.plasmashell", "xwaylandvideobridge", "krunner", "org.kde.krunner"].contains(&c.as_str())
}

/// Language part of the UI locale ("cs" from "cs_CZ.UTF-8").
pub fn ui_lang() -> String {
    for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k) {
            let l: String = v.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            if !l.is_empty() && l != "C" {
                return l;
            }
        }
    }
    "en".into()
}

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn data_dirs() -> Vec<PathBuf> {
    let h = home();
    let mut v = vec![std::env::var("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(&h).join(".local/share"))];
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v.push(PathBuf::from(&h).join(".local/share/flatpak/exports/share"));
    v.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    v
}

/// Installed applications, first file of each id wins (user before system).
pub fn installed_apps() -> Vec<App> {
    let lang = ui_lang();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for d in data_dirs() {
        let Ok(rd) = std::fs::read_dir(d.join("applications")) else { continue };
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
        files.sort();
        for p in files {
            let id = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Ok(c) = std::fs::read_to_string(&p) {
                if let Some(a) = parse_desktop(&id, &c, &lang) {
                    out.push(a);
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// XDG user folders as (key, path), e.g. ("DOWNLOAD", "/home/u/Stažené").
pub fn user_dirs() -> Vec<(String, String)> {
    let h = home();
    let conf = std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(&h).join(".config"));
    std::fs::read_to_string(conf.join("user-dirs.dirs")).map(|c| parse_user_dirs(&c, &h)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use waydive_core::geometry::Rect;

    #[test]
    fn running_apps_are_activated_over_dbus() {
        use std::sync::{Arc, Mutex};
        assert_eq!(app_object_path("com.rtosta.zapzap"), "/com/rtosta/zapzap");
        assert_eq!(app_object_path("org.kde.kate-x"), "/org/kde/kate_x");
        for (owner, activate_ok, want) in [("b true", true, true), ("b false", true, false), ("b true", false, false)] {
            let log = Arc::new(Mutex::new(Vec::<String>::new()));
            let l = log.clone();
            let mut run: crate::kwin::Runner = Box::new(move |cmd: &[&str]| {
                l.lock().unwrap().push(cmd.join(" "));
                if cmd.contains(&"NameHasOwner") { Ok(owner.into()) } else if activate_ok { Ok(String::new()) } else { Err("no interface".into()) }
            });
            assert_eq!(dbus_activate(&mut run, "com.rtosta.zapzap").unwrap(), want);
            let calls = log.lock().unwrap().clone();
            assert_eq!(calls.len(), if owner == "b true" { 2 } else { 1 });
            if calls.len() == 2 {
                assert_eq!(calls[1], "busctl --user call com.rtosta.zapzap /com/rtosta/zapzap org.freedesktop.Application Activate a{sv} 0");
            }
        }
    }

    #[test]
    fn panels_and_untitled_windows_are_hidden() {
        let w = |c: &str, t: &str| WindowInfo { id: "w".into(), title: t.into(), wm_class: c.into(), pid: 1, frame: Rect::new(0.0, 0.0, 1.0, 1.0) };
        assert!(is_app_window(&w("org.kde.dolphin", "Stažené — Dolphin")));
        assert!(!is_app_window(&w("plasmashell", "Desktop")));
        assert!(!is_app_window(&w("org.kde.dolphin", " ")));
    }
}
