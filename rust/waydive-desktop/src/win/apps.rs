//! Installed apps from the Start menu (shortcut files only, nothing runs).

use std::path::{Path, PathBuf};
use waydive_core::find::App;
use waydive_core::win::{app_from_shortcut, BUILTIN_APPS};

fn program_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
    for (var, sub) in [("APPDATA", r"Microsoft\Windows\Start Menu\Programs"), ("ProgramData", r"Microsoft\Windows\Start Menu\Programs")] {
        if let Some(base) = std::env::var_os(var) {
            v.push(PathBuf::from(base).join(sub));
        }
    }
    v
}

fn walk(root: &Path, dir: &Path, depth: u32, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth < 4 {
            walk(root, &p, depth + 1, out);
        } else if p.is_file() {
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().to_string();
            out.push((rel, p));
        }
    }
}

/// (app, shortcut path); user shortcuts before the all-users ones.
pub fn shortcuts() -> Vec<(App, PathBuf)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = vec![];
    for root in program_dirs() {
        let mut files = vec![];
        walk(&root, &root, 0, &mut files);
        files.sort();
        for (rel, full) in files {
            if let Some(a) = app_from_shortcut(&rel, &full.to_string_lossy()) {
                if seen.insert(a.id.clone()) {
                    out.push((a, full));
                }
            }
        }
    }
    out
}

pub fn installed_apps() -> Vec<App> {
    let mut apps: Vec<App> = shortcuts().into_iter().map(|(a, _)| a).collect();
    for (id, _, label) in BUILTIN_APPS {
        if !apps.iter().any(|a| a.id == *id) {
            apps.push(App { id: id.to_string(), name: label.to_string(), local_name: String::new(), generic: "Windows".into(), keywords: String::new() });
        }
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

/// What the shell should open for an app id: its shortcut or a built-in target.
pub fn target_of(id: &str) -> Option<String> {
    if let Some((_, p)) = shortcuts().into_iter().find(|(a, _)| a.id == id) {
        return Some(p.to_string_lossy().to_string());
    }
    BUILTIN_APPS.iter().find(|(i, _, _)| *i == id).map(|(_, t, _)| t.to_string())
}

/// User folders as (key, path) from the shell's known folders, so folders
/// redirected to OneDrive (Documents, Desktop, Pictures) are found; the
/// default paths under the profile are the fallback.
pub fn user_dirs(home: &str) -> Vec<(String, String)> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        SHGetKnownFolderPath, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos,
        KF_FLAG_DEFAULT,
    };
    let fallback = waydive_core::win::known_folders(home);
    let ids = [
        ("DESKTOP", FOLDERID_Desktop),
        ("DOWNLOAD", FOLDERID_Downloads),
        ("DOCUMENTS", FOLDERID_Documents),
        ("PICTURES", FOLDERID_Pictures),
        ("MUSIC", FOLDERID_Music),
        ("VIDEOS", FOLDERID_Videos),
    ];
    ids.iter()
        .map(|(key, id)| {
            let known = unsafe {
                SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            };
            let path = known.filter(|s| !s.is_empty()).or_else(|| fallback.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()));
            (key.to_string(), path.unwrap_or_default())
        })
        .filter(|(_, p)| !p.is_empty())
        .collect()
}
