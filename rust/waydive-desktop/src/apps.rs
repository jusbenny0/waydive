//! Installed applications, open windows and user folders, read from the
//! system (files only, nothing on the desktop is touched).

use std::path::PathBuf;
use waydive_core::controller::WindowInfo;
use waydive_core::find::{parse_desktop, parse_user_dirs, App};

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
    fn panels_and_untitled_windows_are_hidden() {
        let w = |c: &str, t: &str| WindowInfo { id: "w".into(), title: t.into(), wm_class: c.into(), pid: 1, frame: Rect::new(0.0, 0.0, 1.0, 1.0) };
        assert!(is_app_window(&w("org.kde.dolphin", "Stažené — Dolphin")));
        assert!(!is_app_window(&w("plasmashell", "Desktop")));
        assert!(!is_app_window(&w("org.kde.dolphin", " ")));
    }
}
