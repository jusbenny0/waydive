//! Windows mappings that need no Windows: key names -> virtual-key codes,
//! UI Automation control types and properties -> the role and state names the
//! rest of waydive uses (the AT-SPI ones), SendInput plans, Start-menu app
//! names, known folders. Compiled and tested on every OS; the Windows backend
//! (`waydive-desktop/src/win`) only calls the API with what these return.

use crate::find::App;
use crate::geometry::Rect;
use std::collections::BTreeSet;

/// Key name (same names as [`crate::keys::keycode`]) -> (virtual-key code, extended).
/// Extended keys need `KEYEVENTF_EXTENDEDKEY`, otherwise e.g. the arrow keys
/// arrive as the numeric keypad.
pub fn vk(name: &str) -> Option<(u16, bool)> {
    let n = name.to_lowercase();
    let c = n.as_bytes();
    if c.len() == 1 && (c[0].is_ascii_lowercase() || c[0].is_ascii_digit()) {
        return Some((c[0].to_ascii_uppercase() as u16, false));
    }
    if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u16>().ok()) {
        if (1..=24).contains(&f) {
            return Some((0x70 + f - 1, false));
        }
    }
    Some(match n.as_str() {
        "esc" | "escape" => (0x1B, false),
        "backspace" => (0x08, false),
        "tab" => (0x09, false),
        "enter" | "return" => (0x0D, false),
        "space" | " " => (0x20, false),
        "shift" | "leftshift" => (0xA0, false),
        "rightshift" => (0xA1, false),
        "ctrl" | "control" | "leftctrl" => (0xA2, false),
        "rightctrl" => (0xA3, true),
        "alt" | "leftalt" => (0xA4, false),
        "altgr" | "rightalt" => (0xA5, true),
        "super" | "meta" | "win" | "leftmeta" => (0x5B, true),
        "menu" => (0x5D, true),
        "capslock" => (0x14, false),
        "pageup" | "page_up" => (0x21, true),
        "pagedown" | "page_down" => (0x22, true),
        "end" => (0x23, true),
        "home" => (0x24, true),
        "left" => (0x25, true),
        "up" => (0x26, true),
        "right" => (0x27, true),
        "down" => (0x28, true),
        "insert" => (0x2D, true),
        "delete" | "del" => (0x2E, true),
        // OEM keys of a US layout; for text use unicode input instead
        "semicolon" | ";" => (0xBA, false),
        "equal" | "=" => (0xBB, false),
        "comma" | "," => (0xBC, false),
        "minus" | "-" => (0xBD, false),
        "period" | "." => (0xBE, false),
        "slash" | "/" => (0xBF, false),
        "grave" | "`" => (0xC0, false),
        "bracketleft" | "[" => (0xDB, false),
        "backslash" | "\\" => (0xDC, false),
        "bracketright" | "]" => (0xDD, false),
        "apostrophe" | "'" => (0xDE, false),
        _ => return None,
    })
}

/// One keyboard event for SendInput.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEv {
    /// Virtual key: (vk, extended, down).
    Vk(u16, bool, bool),
    /// `KEYEVENTF_UNICODE`: one UTF-16 unit, (unit, down).
    Unit(u16, bool),
}

/// `"ctrl+shift+t"` -> press all in order, release in reverse.
pub fn combo_events(combo: &str) -> Result<Vec<KeyEv>, String> {
    let keys: Vec<String> = combo.split('+').map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect();
    if keys.is_empty() {
        return Err("empty key combo".into());
    }
    let codes = keys.iter().map(|k| vk(k).ok_or_else(|| format!("unknown key {k:?}"))).collect::<Result<Vec<_>, _>>()?;
    let mut ev: Vec<KeyEv> = codes.iter().map(|&(v, e)| KeyEv::Vk(v, e, true)).collect();
    ev.extend(codes.iter().rev().map(|&(v, e)| KeyEv::Vk(v, e, false)));
    Ok(ev)
}

/// Any text as unicode key events (no keyboard layout involved, diacritics and
/// emoji included). Newline and tab are sent as the real keys, because many
/// controls ignore them as characters.
pub fn text_events(text: &str) -> Vec<KeyEv> {
    let mut ev = Vec::new();
    for ch in text.chars() {
        match ch {
            '\r' => {}
            '\n' => ev.extend([KeyEv::Vk(0x0D, false, true), KeyEv::Vk(0x0D, false, false)]),
            '\t' => ev.extend([KeyEv::Vk(0x09, false, true), KeyEv::Vk(0x09, false, false)]),
            c => {
                let mut buf = [0u16; 2];
                for &u in c.encode_utf16(&mut buf).iter() {
                    ev.extend([KeyEv::Unit(u, true), KeyEv::Unit(u, false)]);
                }
            }
        }
    }
    ev
}

/// Screen point -> SendInput absolute coordinates (0..=65535 over the
/// virtual desktop `vs` = SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN).
pub fn absolute_coords(x: i64, y: i64, vs: (i64, i64, i64, i64)) -> (i32, i32) {
    let (vx, vy, vw, vh) = vs;
    let n = |p: i64, o: i64, size: i64| -> i32 {
        if size <= 1 {
            return 0;
        }
        (((p - o).clamp(0, size - 1) * 65535 + (size - 1) / 2) / (size - 1)) as i32
    };
    (n(x, vx, vw), n(y, vy, vh))
}

/// UIA control type id -> role name used everywhere else (AT-SPI names, so
/// the filter in `tree.rs`, the safety rules and the guides work unchanged).
pub fn uia_role(control_type: i32, is_password: bool) -> &'static str {
    match control_type {
        50000 => "push button",
        50001 => "calendar",
        50002 => "check box",
        50003 => "combo box",
        50004 => if is_password { "password text" } else { "text" }, // Edit
        50005 => "link",
        50006 => "image",
        50007 => "list item",
        50008 => "list",
        50009 => "menu",
        50010 => "menu bar",
        50011 => "menu item",
        50012 => "progress bar",
        50013 => "radio button",
        50014 => "scroll bar",
        50015 => "slider",
        50016 => "spin button",
        50017 => "status bar",
        50018 => "page tab list",
        50019 => "page tab",
        50020 => "label", // Text
        50021 => "tool bar",
        50022 => "tool tip",
        50023 => "tree",
        50024 => "tree item",
        50025 => "unknown", // Custom
        50026 => "panel",   // Group
        50027 => "unknown", // Thumb
        50028 => "table",   // DataGrid
        50029 => "table cell", // DataItem
        50030 => "document text",
        50031 => "push button", // SplitButton
        50032 => "frame",       // Window
        50033 => "panel",       // Pane
        50034 => "heading",     // Header
        50035 => "table column header", // HeaderItem
        50036 => "table",
        50037 => "title bar",
        50038 => "separator",
        50039 => "unknown", // SemanticZoom
        50040 => "tool bar", // AppBar
        _ => "unknown",
    }
}

/// Properties read per element, enough to build a `RawNode`.
#[derive(Debug, Clone, Default)]
pub struct UiaProps {
    pub control_type: i32,
    pub name: String,
    /// BoundingRectangle in screen pixels.
    pub rect: Option<Rect>,
    pub offscreen: bool,
    pub enabled: bool,
    pub focused: bool,
    pub password: bool,
    /// Value pattern present and not read-only.
    pub value_editable: bool,
    pub value: String,
    /// TogglePattern state: 0 off, 1 on, 2 indeterminate.
    pub toggle: Option<i32>,
    /// ExpandCollapse state: 0 collapsed, 1 expanded, 2 partially, 3 leaf.
    pub expand: Option<i32>,
    pub selected: Option<bool>,
    pub invoke: bool,
    pub keyboard_focusable: bool,
}

/// Lower-case states as in `RawNode::states`.
pub fn uia_states(p: &UiaProps) -> BTreeSet<String> {
    let mut s = BTreeSet::new();
    let mut add = |x: &str| {
        s.insert(x.to_string());
    };
    if !p.offscreen && p.rect.is_some_and(|r| !r.is_empty()) {
        add("showing");
        add("visible");
    }
    if !p.enabled {
        add("disabled");
    }
    if p.focused {
        add("focused");
    }
    if p.keyboard_focusable {
        add("focusable");
    }
    if p.value_editable && p.enabled {
        add("editable");
    }
    if p.toggle == Some(1) {
        add("checked");
    }
    if matches!(p.expand, Some(1) | Some(2)) {
        add("expanded");
    }
    if p.selected == Some(true) {
        add("selected");
    }
    s
}

/// Action names (as AT-SPI calls them) the element supports.
pub fn uia_actions(p: &UiaProps) -> Vec<String> {
    let mut a = Vec::new();
    if p.invoke {
        a.push("click".to_string());
    }
    if p.toggle.is_some() {
        a.push("toggle".to_string());
    }
    if p.expand.is_some_and(|e| e != 3) {
        a.push("expand or collapse".to_string());
    }
    if p.selected.is_some() {
        a.push("select".to_string());
    }
    a
}

/// Raw node of one element; `frame` origin makes the rect window-local.
pub fn uia_raw_node(p: &UiaProps, frame: &Rect, handle: String) -> crate::tree::RawNode {
    let role = uia_role(p.control_type, p.password);
    crate::tree::RawNode {
        role: role.into(),
        name: p.name.trim().to_string(),
        local: p.rect.map(|r| Rect::new(r.x - frame.x, r.y - frame.y, r.w, r.h)),
        states: uia_states(p),
        actions: uia_actions(p),
        editable_iface: p.value_editable,
        text: if p.password { String::new() } else { p.value.clone() },
        children: vec![],
        handle,
    }
}

/// Windows popups (context menus, combo drop-downs) are separate top-level
/// windows of class `#32768` (classic menus) or UIA control type Menu.
pub fn is_popup_class(class: &str) -> bool {
    class == "#32768" || class.eq_ignore_ascii_case("DropDown") || class.eq_ignore_ascii_case("Xaml_WindowedPopupClass")
}

/// Windows that are the shell, not apps (taskbar, desktop, overlays).
pub fn is_shell_window(class: &str, exe: &str, title: &str) -> bool {
    const CLASSES: &[&str] = &["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW", "Windows.UI.Core.CoreWindow", "#32768", "tooltips_class32", "NotifyIconOverflowWindow"];
    title.trim().is_empty() || CLASSES.iter().any(|c| c.eq_ignore_ascii_case(class)) || exe.eq_ignore_ascii_case("ShellExperienceHost.exe") || exe.eq_ignore_ascii_case("StartMenuExperienceHost.exe") || exe.eq_ignore_ascii_case("SearchHost.exe")
}

/// `C:\Windows\System32\notepad.exe` -> `notepad.exe` (used as the window class
/// for the safety rules, like the Wayland app id on Linux).
pub fn exe_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

/// App id from a display name: "Příkazový řádek" -> "prikazovy-radek".
/// Passes the controller's id check (letters, digits, . - _).
pub fn app_id(name: &str) -> String {
    let f = crate::find::fold(name);
    let mut id = String::new();
    for c in f.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
            id.push(c);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_string()
}

/// Apps that have no Start-menu shortcut on every Windows (Store apps,
/// system tools): id -> what the shell opens. Nothing else is ever started
/// by name, so `launch_app` cannot run an arbitrary program.
pub const BUILTIN_APPS: &[(&str, &str, &str)] = &[
    ("notepad", "notepad.exe", "Notepad / Poznámkový blok"),
    ("explorer", "explorer.exe", "File Explorer / Průzkumník souborů"),
    ("settings", "ms-settings:", "Settings / Nastavení"),
    ("calculator", "calc.exe", "Calculator / Kalkulačka"),
    ("paint", "mspaint.exe", "Paint"),
];

/// Start-menu shortcut (relative path below a Programs folder, e.g.
/// `Accessories\Notepad.lnk`) -> App with a short id; `launch` finds the
/// shortcut again by that id and opens it with the shell, so no command
/// line is ever built from model input.
pub fn app_from_shortcut(rel: &str, full_path: &str) -> Option<App> {
    let file = rel.rsplit(['\\', '/']).next()?;
    let name = file.strip_suffix(".lnk").or_else(|| file.strip_suffix(".LNK")).or_else(|| file.strip_suffix(".url"))?;
    let low = name.to_lowercase();
    if low.contains("uninstall") || low.contains("odinstal") || low.starts_with("readme") || low.contains("help") && low.contains("documentation") {
        return None;
    }
    let folder = rel.rsplit_once(['\\', '/']).map(|(d, _)| d.rsplit(['\\', '/']).next().unwrap_or(d)).unwrap_or("");
    let _ = full_path;
    Some(App {
        id: app_id(name),
        name: name.to_string(),
        local_name: String::new(),
        generic: folder.to_string(),
        keywords: String::new(),
    })
}

/// Files the shell would run instead of open (`open_path` refuses them).
pub fn is_windows_executable(path: &str) -> bool {
    const EXT: &[&str] = &["exe", "com", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp", "lnk", "url", "scr", "pif", "hta", "reg", "cpl", "jar", "appref-ms", "application", "msc", "inf", "sct", "gadget", "settingcontent-ms"];
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path).trim_end_matches(['.', ' ']).to_lowercase();
    file.rsplit_once('.').is_some_and(|(_, e)| EXT.contains(&e))
}

/// Known folders under the user profile -> the keys `resolve_folder` uses.
/// Windows shows localized names ("Stažené soubory") but keeps English paths.
pub fn known_folders(profile: &str) -> Vec<(String, String)> {
    let sep = if profile.contains('/') && !profile.contains('\\') { '/' } else { '\\' };
    let p = profile.trim_end_matches(['\\', '/']);
    [("DESKTOP", "Desktop"), ("DOWNLOAD", "Downloads"), ("DOCUMENTS", "Documents"), ("PICTURES", "Pictures"), ("MUSIC", "Music"), ("VIDEOS", "Videos")]
        .iter()
        .map(|(k, d)| (k.to_string(), format!("{p}{sep}{d}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_keys() {
        assert_eq!(vk("a"), Some((0x41, false)));
        assert_eq!(vk("Z"), Some((0x5A, false)));
        assert_eq!(vk("5"), Some((0x35, false)));
        assert_eq!(vk("f10"), Some((0x79, false)));
        assert_eq!(vk("f24"), Some((0x87, false)));
        assert_eq!(vk("left"), Some((0x25, true)), "arrows are extended keys");
        assert_eq!(vk("win"), Some((0x5B, true)));
        assert_eq!(vk("f25"), None);
        assert_eq!(vk("nope"), None);
        // every key name of the Linux table has a Windows code too
        for k in ["esc", "minus", "equal", "backspace", "tab", "enter", "ctrl", "semicolon", "apostrophe", "grave", "shift",
                  "backslash", "comma", "period", "slash", "alt", "space", "capslock", "rightctrl", "altgr", "home", "up",
                  "pageup", "left", "right", "end", "down", "pagedown", "insert", "delete", "super", "menu", "bracketleft"] {
            assert!(vk(k).is_some(), "{k}");
            assert!(crate::keys::keycode(k).is_some(), "{k}");
        }
    }

    #[test]
    fn combos_press_in_order_release_reversed() {
        assert_eq!(combo_events("ctrl+shift+t").unwrap(), vec![
            KeyEv::Vk(0xA2, false, true), KeyEv::Vk(0xA0, false, true), KeyEv::Vk(0x54, false, true),
            KeyEv::Vk(0x54, false, false), KeyEv::Vk(0xA0, false, false), KeyEv::Vk(0xA2, false, false),
        ]);
        assert!(combo_events("ctrl+bogus").is_err());
        assert!(combo_events("").is_err());
    }

    #[test]
    fn unicode_text_with_diacritics_and_surrogates() {
        let ev = text_events("ř\n😀");
        assert_eq!(ev[0], KeyEv::Unit(0x0159, true));
        assert_eq!(ev[1], KeyEv::Unit(0x0159, false));
        assert_eq!(ev[2], KeyEv::Vk(0x0D, false, true));
        assert_eq!(&ev[4..], &[KeyEv::Unit(0xD83D, true), KeyEv::Unit(0xD83D, false), KeyEv::Unit(0xDE00, true), KeyEv::Unit(0xDE00, false)]);
        assert!(text_events("a\r\n").iter().all(|e| *e != KeyEv::Unit(0x0D, true)), "CR dropped");
    }

    #[test]
    fn absolute_mouse_coordinates() {
        let vs = (0, 0, 1920, 1080);
        assert_eq!(absolute_coords(0, 0, vs), (0, 0));
        assert_eq!(absolute_coords(1919, 1079, vs), (65535, 65535));
        assert_eq!(absolute_coords(5000, -5, vs), (65535, 0), "clamped to the desktop");
        // second monitor left of the primary one
        let (x, _) = absolute_coords(-1920, 10, (-1920, 0, 3840, 1080));
        assert_eq!(x, 0);
        assert_eq!(absolute_coords(1, 1, (0, 0, 1, 1)), (0, 0));
    }

    #[test]
    fn uia_maps_to_atspi_roles_and_states() {
        assert_eq!(uia_role(50000, false), "push button");
        assert_eq!(uia_role(50004, false), "text");
        assert_eq!(uia_role(50004, true), "password text");
        assert_eq!(uia_role(50009, false), "menu");
        assert_eq!(uia_role(99999, false), "unknown");
        for t in [50000, 50002, 50003, 50004, 50005, 50007, 50011, 50013, 50019, 50024, 50029, 50030] {
            assert!(crate::tree::INTERACTIVE_ROLES.contains(&uia_role(t, false)), "{t}");
        }
        let p = UiaProps {
            control_type: 50004, name: " Hledat ".into(), rect: Some(Rect::new(110.0, 220.0, 200.0, 30.0)),
            enabled: true, focused: true, value_editable: true, value: "abc".into(), keyboard_focusable: true, ..Default::default()
        };
        let n = uia_raw_node(&p, &Rect::new(100.0, 200.0, 800.0, 600.0), "h1".into());
        assert_eq!(n.role, "text");
        assert_eq!(n.name, "Hledat");
        assert_eq!(n.local, Some(Rect::new(10.0, 20.0, 200.0, 30.0)));
        assert!(n.states.contains("showing") && n.states.contains("editable") && n.states.contains("focused"));
        assert_eq!(n.text, "abc");
        let pw = UiaProps { password: true, ..p.clone() };
        let n = uia_raw_node(&pw, &Rect::new(0.0, 0.0, 1.0, 1.0), "h2".into());
        assert_eq!((n.role.as_str(), n.text.as_str()), ("password text", ""), "password value never read");
        let off = UiaProps { offscreen: true, ..p.clone() };
        assert!(!uia_states(&off).contains("showing"));
        let dis = UiaProps { enabled: false, ..p };
        let st = uia_states(&dis);
        assert!(st.contains("disabled") && !st.contains("editable"));
        let t = UiaProps { toggle: Some(1), expand: Some(3), invoke: true, selected: Some(true), ..Default::default() };
        assert_eq!(uia_actions(&t), ["click", "toggle", "select"]);
        assert!(uia_states(&t).contains("checked") && uia_states(&t).contains("selected"));
    }

    #[test]
    fn a_flattened_uia_tree_is_numbered_like_atspi() {
        use crate::geometry::WindowFrame;
        use crate::tree::{flatten, Limits};
        let frame = Rect::new(100.0, 100.0, 800.0, 600.0);
        let mk = |t: i32, name: &str, r: Rect| uia_raw_node(&UiaProps { control_type: t, name: name.into(), rect: Some(r), enabled: true, invoke: true, ..Default::default() }, &frame, String::new());
        let mut root = mk(50032, "Bez názvu – Poznámkový blok", frame);
        root.children = vec![mk(50000, "Uložit", Rect::new(120.0, 130.0, 60.0, 24.0)), mk(50026, "", Rect::new(100.0, 160.0, 800.0, 500.0))];
        root.children[1].children = vec![mk(50004, "", Rect::new(110.0, 170.0, 780.0, 480.0))];
        let (nodes, cut) = flatten(&root, &WindowFrame { frame, client_width: None, client_height: None }, &Limits::default());
        assert!(!cut);
        let names: Vec<(&str, &str)> = nodes.iter().map(|n| (n.role.as_str(), n.name.as_str())).collect();
        assert_eq!(names, [("push button", "Uložit"), ("text", "")]);
        assert_eq!(nodes[0].bbox.center(), (150, 142), "back in screen coordinates");
    }

    #[test]
    fn shell_windows_and_popups() {
        assert!(is_shell_window("Shell_TrayWnd", "explorer.exe", "x"));
        assert!(is_shell_window("CabinetWClass", "explorer.exe", " "));
        assert!(!is_shell_window("CabinetWClass", "explorer.exe", "Stažené soubory"));
        assert!(is_shell_window("Windows.UI.Core.CoreWindow", "SearchHost.exe", "Hledat"));
        assert!(is_popup_class("#32768"));
        assert!(!is_popup_class("Notepad"));
        assert_eq!(exe_name(r"C:\Windows\System32\notepad.exe"), "notepad.exe");
        assert_eq!(exe_name("pwsh.exe"), "pwsh.exe");
    }

    #[test]
    fn start_menu_shortcuts_and_folders() {
        let a = app_from_shortcut(r"Accessories\Notepad.lnk", r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Accessories\Notepad.lnk").unwrap();
        assert_eq!((a.id.as_str(), a.name.as_str(), a.generic.as_str()), ("notepad", "Notepad", "Accessories"));
        assert_eq!(app_id("Příkazový řádek"), "prikazovy-radek");
        assert_eq!(app_id("Visual Studio Code (User)"), "visual-studio-code-user");
        assert_eq!(app_id("7-Zip File Manager"), "7-zip-file-manager");
        assert!(BUILTIN_APPS.iter().all(|(id, _, _)| app_id(id) == *id));
        for p in [r"C:\x\setup.EXE", "a.ps1", r"C:\x\run.bat. ", "x.lnk", "y.msi", "z.hta"] {
            assert!(is_windows_executable(p), "{p}");
        }
        for p in [r"C:\x\notes.txt", r"C:\Users\adam\Downloads", "photo.jpg", "report.pdf"] {
            assert!(!is_windows_executable(p), "{p}");
        }
        assert!(app_from_shortcut(r"7-Zip\Uninstall 7-Zip.lnk", "x").is_none());
        assert!(app_from_shortcut("Firefox.lnk", "y").is_some_and(|a| a.generic.is_empty()));
        assert!(app_from_shortcut("notes.txt", "z").is_none());
        let dirs = known_folders(r"C:\Users\adam\");
        assert!(dirs.contains(&("DOWNLOAD".into(), r"C:\Users\adam\Downloads".into())));
        assert_eq!(crate::find::resolve_folder("Stažené", &dirs, r"C:\Users\adam"), r"C:\Users\adam\Downloads");
        assert_eq!(crate::find::resolve_folder("~", &dirs, r"C:\Users\adam"), r"C:\Users\adam");
    }
}
