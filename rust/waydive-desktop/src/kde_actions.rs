//! Menu and toolbar actions of KDE applications over D-Bus.
//!
//! KXmlGui apps export every action of a main window as
//! `/<app>/<Window>_<n>/actions/<name>` with `org.qtproject.Qt.QAction`
//! (`trigger`, property `text`, `enabled`). Seen live on Dolphin 21. 12. 2026:
//! 132 actions, e.g. `create_dir` "Create Folder…". This reaches menu items that
//! need no pointer and no visible menu (F10 for "Create Folder" never worked).
//! All calls go through `busctl`, so the logic is tested with a fake runner.

use crate::kwin::Runner;
use serde_json::Value;
use waydive_core::controller::AppAction;

fn call_json(run: &mut Runner, args: &[&str]) -> Result<Value, String> {
    let mut cmd = vec!["busctl", "--user", "--json=short", "call"];
    cmd.extend_from_slice(args);
    let out = run(&cmd)?;
    serde_json::from_str(out.trim()).map_err(|e| format!("busctl output: {e}"))
}

/// Well-known bus names owned by process `pid` (an app may have several).
pub fn names_of_pid(run: &mut Runner, pid: u32) -> Result<Vec<String>, String> {
    let v = call_json(run, &["org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames"])?;
    let names: Vec<String> = v["data"][0].as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(String::from)).collect()).unwrap_or_default();
    let mut out = vec![];
    for n in names.into_iter().filter(|n| !n.starts_with(':') && n != "org.freedesktop.DBus") {
        let Ok(p) = call_json(run, &["org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetConnectionUnixProcessID", "s", &n]) else { continue };
        if p["data"][0].as_u64() == Some(pid as u64) {
            out.push(n);
        }
    }
    Ok(out)
}

/// Main-window objects that export actions: `/dolphin/Dolphin_1` -> action names.
pub fn windows_with_actions(paths: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = vec![];
    for p in paths.lines().map(str::trim) {
        let Some((win, action)) = p.rsplit_once("/actions/") else { continue };
        if action.is_empty() || action.contains('/') || win.matches('/').count() != 2 {
            continue;
        }
        match out.iter_mut().find(|(w, _)| w == win) {
            Some((_, a)) => a.push(action.to_string()),
            None => out.push((win.to_string(), vec![action.to_string()])),
        }
    }
    out
}

/// The app's bus name and main-window object for the active window.
/// Several main windows in one process: the one whose QWidget says
/// `isActiveWindow`; if that cannot be read, refuse rather than guess.
pub fn locate(run: &mut Runner, pid: u32) -> Result<(String, String, Vec<String>), String> {
    for name in names_of_pid(run, pid)? {
        let Ok(tree) = run(&["busctl", "--user", "tree", "--list", &name]) else { continue };
        let wins = windows_with_actions(&tree);
        match wins.len() {
            0 => continue,
            1 => {
                let (w, a) = wins.into_iter().next().unwrap();
                return Ok((name, w, a));
            }
            _ => {
                for (w, a) in &wins {
                    let active = run(&["busctl", "--user", "get-property", &name, w, "org.qtproject.Qt.QWidget", "isActiveWindow"]);
                    if active.is_ok_and(|s| s.trim() == "b true") {
                        return Ok((name, w.clone(), a.clone()));
                    }
                }
                return Err(format!("{} windows of this app export actions and the active one is unknown; close the others", wins.len()));
            }
        }
    }
    Err("this app exports no actions over D-Bus (only KDE apps built with KXmlGui do)".into())
}

/// Text (without '&' and '…'), enabled flag, checkable/checked of one action.
fn props(run: &mut Runner, name: &str, path: &str) -> (String, bool, Option<bool>) {
    let Ok(v) = call_json(run, &[name, path, "org.freedesktop.DBus.Properties", "GetAll", "s", "org.qtproject.Qt.QAction"]) else {
        return (String::new(), true, None);
    };
    let d = &v["data"][0];
    let text = d["text"]["data"].as_str().unwrap_or("").replace('&', "").trim_end_matches('…').trim().to_string();
    let enabled = d["enabled"]["data"].as_bool().unwrap_or(true);
    let checked = d["checkable"]["data"].as_bool().unwrap_or(false).then(|| d["checked"]["data"].as_bool().unwrap_or(false));
    (text, enabled, checked)
}

pub fn list(run: &mut Runner, pid: u32) -> Result<Vec<AppAction>, String> {
    let (name, win, actions) = locate(run, pid)?;
    Ok(actions
        .iter()
        .map(|a| {
            let (text, enabled, checked) = props(run, &name, &format!("{win}/actions/{a}"));
            AppAction { name: a.clone(), text, enabled, checked }
        })
        .collect())
}

pub fn trigger(run: &mut Runner, pid: u32, action: &str) -> Result<(), String> {
    let (name, win, actions) = locate(run, pid)?;
    if !actions.iter().any(|a| a == action) {
        return Err(format!("no action {action:?} in this window (list them with app_actions)"));
    }
    // returns at once even when the action opens a dialog (measured: 4 ms)
    run(&["busctl", "--user", "--timeout=5", "call", &name, &format!("{win}/actions/{action}"), "org.qtproject.Qt.QAction", "trigger"]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const TREE: &str = "/\n/FileUndoManager\n/MainApplication\n/dolphin\n/dolphin/Dolphin_1\n/dolphin/Dolphin_1/actions\n/dolphin/Dolphin_1/actions/create_dir\n/dolphin/Dolphin_1/actions/move_to_trash\n";

    fn fake(tree: &'static str, log: Arc<Mutex<Vec<String>>>) -> Runner {
        Box::new(move |cmd: &[&str]| {
            let c = cmd.join(" ");
            log.lock().unwrap().push(c.clone());
            Ok(if c.ends_with("ListNames") {
                r#"{"type":"as","data":[["org.freedesktop.DBus",":1.5","org.kde.dolphin-77","org.kde.kded6"]]}"#.into()
            } else if c.contains("GetConnectionUnixProcessID s org.kde.dolphin-77") {
                r#"{"type":"u","data":[77]}"#.into()
            } else if c.contains("GetConnectionUnixProcessID") {
                r#"{"type":"u","data":[5]}"#.into()
            } else if c.contains("tree --list org.kde.dolphin") {
                tree.into()
            } else if c.contains("tree --list") {
                "/\n/modules\n/modules/kded\n".into()
            } else if c.contains("GetAll") && c.contains("create_dir") {
                r#"{"type":"a{sv}","data":[{"text":{"type":"s","data":"Create &Folder…"},"enabled":{"type":"b","data":true},"checkable":{"type":"b","data":false}}]}"#.into()
            } else if c.contains("GetAll") {
                r#"{"type":"a{sv}","data":[{"text":{"type":"s","data":"Move to Trash"},"enabled":{"type":"b","data":false}}]}"#.into()
            } else if c.contains("isActiveWindow") {
                if c.contains("Dolphin_2") { "b true".into() } else { "b false".into() }
            } else {
                String::new()
            })
        })
    }

    #[test]
    fn finds_the_window_by_pid_and_lists_actions() {
        let log = Arc::new(Mutex::new(vec![]));
        let mut run = fake(TREE, log.clone());
        let a = list(&mut run, 77).unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(a[0], AppAction { name: "create_dir".into(), text: "Create Folder".into(), enabled: true, checked: None });
        assert!(!a[1].enabled);
        trigger(&mut run, 77, "create_dir").unwrap();
        assert!(log.lock().unwrap().last().unwrap().ends_with("/dolphin/Dolphin_1/actions/create_dir org.qtproject.Qt.QAction trigger"));
        assert!(trigger(&mut run, 77, "nope").unwrap_err().starts_with("no action"));
        assert!(list(&mut run, 5).unwrap_err().contains("exports no actions"), "kded has no actions");
    }

    #[test]
    fn several_windows_pick_the_active_one() {
        let tree: &'static str = "/dolphin/Dolphin_1/actions/create_dir\n/dolphin/Dolphin_2/actions/create_dir\n";
        let log = Arc::new(Mutex::new(vec![]));
        let mut run = fake(tree, log.clone());
        trigger(&mut run, 77, "create_dir").unwrap();
        assert!(log.lock().unwrap().last().unwrap().contains("/dolphin/Dolphin_2/actions/create_dir"));
        assert_eq!(windows_with_actions("/a/B_1/actions/x\n/a/B_1/actions\n/a/B_1/actions/y/z\n/deep/a/B/actions/q\n"), vec![("/a/B_1".to_string(), vec!["x".to_string()])]);
    }
}
