//! `Platform` for KDE Plasma 6 on Wayland: AT-SPI over D-Bus for reading
//! and element actions, KWin (kdotool) for windows and the pointer position,
//! a uinput device for pointer and keys, wl-clipboard for pasting text,
//! zenity for confirmations.
//!
//! Nothing touches the desktop until the first call that needs it: the
//! accessibility bus is switched on at the first snapshot and the uinput
//! device is created at the first input. [`LinuxPlatform::shutdown`] restores
//! the accessibility switch.

use crate::atspi_tree::{A11ySwitch, Reader};
use crate::kwin::{system_runner, KWin};
use crate::uinput::{button_code, click_frames, combo_frames, scroll_frame, Ev, Uinput, UinputPointer, EV_KEY};
use std::process::{Command, Stdio};
use std::time::Duration;
use waydive_core::controller::{Capture, Confirmer, PResult, Platform, WindowInfo};
use waydive_core::pointer::{move_to, LoopConfig};
use waydive_core::safety::{zenity_command, ActionContext, Verdict};
use waydive_core::tree::{Limits, Node, Snapshot};

pub struct LinuxPlatform {
    rt: tokio::runtime::Runtime,
    kwin: KWin,
    a11y: Option<A11ySwitch>,
    reader: Option<Reader>,
    input: Option<Uinput>,
    pub settle: Duration,
}

impl LinuxPlatform {
    pub fn new() -> std::io::Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        Ok(Self { rt, kwin: KWin::new(system_runner()), a11y: None, reader: None, input: None, settle: Duration::from_millis(12) })
    }

    fn reader(&mut self) -> PResult<&Reader> {
        if self.reader.is_none() {
            if self.a11y.is_none() {
                self.a11y = Some(self.rt.block_on(A11ySwitch::enable()).map_err(|e| e.to_string())?);
            }
            self.reader = Some(self.rt.block_on(Reader::connect()).map_err(|e| e.to_string())?);
        }
        Ok(self.reader.as_ref().unwrap())
    }

    fn input(&mut self) -> PResult<&mut Uinput> {
        if self.input.is_none() {
            self.input = Some(Uinput::create().map_err(|e| format!("uinput: {e} (is the user in group input?)"))?);
            std::thread::sleep(Duration::from_millis(300)); // let the compositor pick the device up
        }
        Ok(self.input.as_mut().unwrap())
    }

    fn send(&mut self, frames: &[Vec<Ev>], gap: Duration) -> PResult<()> {
        self.input()?.send(frames, gap).map_err(|e| e.to_string())
    }

    pub fn move_pointer(&mut self, x: i64, y: i64) -> PResult<(i64, i64)> {
        self.input()?;
        let settle = self.settle;
        let (dev, kwin) = (self.input.as_mut().unwrap(), &mut self.kwin);
        let mut io = UinputPointer { dev, position: || kwin.pointer(), settle };
        move_to(&mut io, x, y, &LoopConfig::default())
    }

    /// Restore the accessibility switch (call before exiting).
    pub fn shutdown(&mut self) {
        self.reader = None;
        if let Some(sw) = self.a11y.take() {
            let _ = self.rt.block_on(sw.restore());
        }
    }

    pub fn kwin(&mut self) -> &mut KWin {
        &mut self.kwin
    }
}

impl Drop for LinuxPlatform {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Keys for one ASCII character on a US layout (what `ydotool type` sends).
pub fn ascii_combo(c: char) -> Option<String> {
    const SHIFTED: &[(char, &str)] = &[
        ('!', "1"), ('@', "2"), ('#', "3"), ('$', "4"), ('%', "5"), ('^', "6"), ('&', "7"), ('*', "8"),
        ('(', "9"), (')', "0"), ('_', "minus"), ('+', "equal"), ('{', "bracketleft"), ('}', "bracketright"),
        (':', "semicolon"), ('"', "apostrophe"), ('~', "grave"), ('|', "backslash"), ('<', "comma"),
        ('>', "period"), ('?', "slash"),
    ];
    match c {
        'a'..='z' | '0'..='9' => Some(c.to_string()),
        'A'..='Z' => Some(format!("shift+{}", c.to_ascii_lowercase())),
        ' ' => Some("space".into()),
        '\n' => Some("enter".into()),
        '\t' => Some("tab".into()),
        '-' | '=' | '[' | ']' | ';' | '\'' | '`' | '\\' | ',' | '.' | '/' => Some(c.to_string()),
        _ => SHIFTED.iter().find(|(s, _)| *s == c).map(|(_, k)| format!("shift+{k}")),
    }
}

fn spawn_detached(cmd: &[&str]) -> PResult<()> {
    let mut c = Command::new(cmd[0]);
    c.args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Claude sessions set NO_AT_BRIDGE=1; a GTK app started with it never joins
    // the accessibility bus, so waydive could not read it afterwards.
    c.env_remove("NO_AT_BRIDGE");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn().map(|_| ()).map_err(|e| format!("{}: {e}", cmd[0]))
}

impl Platform for LinuxPlatform {
    fn active_window(&mut self) -> PResult<WindowInfo> {
        self.kwin.active_window()
    }

    fn snapshot(&mut self, win: &WindowInfo, max_nodes: usize) -> PResult<Snapshot> {
        let limits = Limits { max_nodes, ..Default::default() };
        let (pid, title, class, frame) = (win.pid, win.title.clone(), win.wm_class.clone(), win.frame);
        self.reader()?;
        if let Some(sw) = self.a11y.as_mut() {
            self.rt.block_on(sw.ensure()).map_err(|e| e.to_string())?;
        }
        let reader = self.reader.as_ref().unwrap();
        self.rt.block_on(reader.snapshot(pid, &title, &class, frame, &limits)).map_err(|e| e.to_string())
    }

    fn keyboard_focus(&mut self, win: &WindowInfo) -> Option<(bool, Option<f64>)> {
        self.reader().ok()?;
        let reader = self.reader.as_ref().unwrap();
        self.rt.block_on(reader.focus_state(win.pid, &win.title, win.frame)).ok().flatten()
    }

    fn do_default_action(&mut self, node: &Node) -> Option<String> {
        self.reader().ok()?;
        let reader = self.reader.as_ref().unwrap();
        self.rt.block_on(reader.do_default_action(&node.handle))
    }

    fn grab_focus(&mut self, node: &Node) -> bool {
        if self.reader().is_err() {
            return false;
        }
        let reader = self.reader.as_ref().unwrap();
        self.rt.block_on(reader.grab_focus(&node.handle))
    }

    fn insert_text(&mut self, node: &Node, text: &str) -> bool {
        if !node.editable || self.reader().is_err() {
            return false;
        }
        let reader = self.reader.as_ref().unwrap();
        self.rt.block_on(reader.insert_text(&node.handle, text))
    }

    fn click(&mut self, x: i64, y: i64, button: &str, count: u32) -> PResult<()> {
        let b = button_code(button).ok_or_else(|| format!("unknown button {button}"))?;
        self.move_pointer(x, y)?;
        self.send(&click_frames(b, count.max(1)), Duration::from_millis(if count > 1 { 60 } else { 15 }))
    }

    fn scroll(&mut self, x: i64, y: i64, amount: i32) -> PResult<()> {
        self.move_pointer(x, y)?;
        self.send(&[scroll_frame(amount)], Duration::ZERO)
    }

    fn key(&mut self, combo: &str) -> PResult<()> {
        let frames = combo_frames(combo)?;
        self.send(&frames, Duration::from_millis(8))
    }

    fn type_ascii(&mut self, text: &str) -> PResult<()> {
        let mut frames: Vec<Vec<Ev>> = Vec::new();
        for c in text.chars() {
            let combo = ascii_combo(c).ok_or_else(|| format!("cannot type {c:?} with keys; use paste"))?;
            frames.extend(combo_frames(&combo)?);
        }
        debug_assert!(frames.iter().all(|f| f.iter().all(|e| e.0 == EV_KEY)));
        self.send(&frames, Duration::from_millis(4))
    }

    /// Put `text` on the clipboard, paste, then restore the old clipboard.
    /// (The text stays in Klipper's history: known limitation.)
    fn paste(&mut self, text: &str, terminal: bool) -> PResult<()> {
        let old = Command::new("wl-paste").arg("--no-newline").output().ok().filter(|o| o.status.success()).map(|o| o.stdout);
        let st = Command::new("wl-copy").arg("--").arg(text).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| format!("wl-copy: {e}"))?;
        if !st.success() {
            return Err("wl-copy failed".into());
        }
        std::thread::sleep(Duration::from_millis(50));
        self.key(if terminal { "ctrl+shift+v" } else { "ctrl+v" })?;
        std::thread::sleep(Duration::from_millis(150));
        match old {
            Some(bytes) => {
                if let Ok(mut child) = Command::new("wl-copy").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                    use std::io::Write;
                    if let Some(mut si) = child.stdin.take() {
                        let _ = si.write_all(&bytes);
                    }
                    let _ = child.wait();
                }
            }
            None => {
                let _ = Command::new("wl-copy").arg("--clear").stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
        }
        Ok(())
    }

    fn launch(&mut self, desktop_id: &str) -> PResult<()> {
        // already running (maybe only as a tray icon): show its window
        if crate::apps::dbus_activate(&mut crate::kwin::system_runner(), desktop_id).unwrap_or(false) {
            return Ok(());
        }
        spawn_detached(&["kstart", "--application", desktop_id])
    }

    fn open(&mut self, path: &str) -> PResult<()> {
        spawn_detached(&["kioclient", "exec", path])
    }

    fn find_windows(&mut self, pattern: &str, by_class: bool) -> PResult<Vec<String>> {
        self.kwin.find(pattern, by_class)
    }

    fn app_actions(&mut self, win: &WindowInfo) -> PResult<Vec<waydive_core::controller::AppAction>> {
        crate::kde_actions::list(&mut crate::kwin::system_runner(), win.pid)
    }

    fn trigger_app_action(&mut self, win: &WindowInfo, name: &str) -> PResult<()> {
        crate::kde_actions::trigger(&mut crate::kwin::system_runner(), win.pid, name)
    }

    fn list_windows(&mut self) -> PResult<Vec<WindowInfo>> {
        let ids = self.kwin.find(".", false)?;
        Ok(ids.iter().filter_map(|w| self.kwin.window(w).ok()).filter(crate::apps::is_app_window).collect())
    }

    fn activate(&mut self, wid: &str) -> PResult<()> {
        self.kwin.activate(wid)
    }

    fn screenshot(&mut self, win: &WindowInfo, max_side: Option<u32>) -> PResult<Capture> {
        crate::screenshot::capture_active_window(win.frame, None, max_side)
    }
}

/// zenity dialog: default button Deny, timeout = deny, only exit code 0 is yes.
pub struct ZenityConfirmer {
    pub timeout_s: u32,
}

impl Confirmer for ZenityConfirmer {
    fn confirm(&self, ctx: &ActionContext, verdict: &Verdict) -> bool {
        let cmd = zenity_command(ctx, verdict, self.timeout_s);
        Command::new(&cmd[0]).args(&cmd[1..]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }
}

/// Used when zenity is missing: never allows anything risky.
pub struct DenyAll;

impl Confirmer for DenyAll {
    fn confirm(&self, _: &ActionContext, _: &Verdict) -> bool {
        false
    }
}

pub fn default_confirmer() -> Box<dyn Confirmer> {
    let has_zenity = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").is_file()));
    if has_zenity { Box::new(ZenityConfirmer { timeout_s: 60 }) } else { Box::new(DenyAll) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_typing_map() {
        assert_eq!(ascii_combo('a').as_deref(), Some("a"));
        assert_eq!(ascii_combo('Q').as_deref(), Some("shift+q"));
        assert_eq!(ascii_combo('?').as_deref(), Some("shift+slash"));
        assert_eq!(ascii_combo('/').as_deref(), Some("/"));
        assert_eq!(ascii_combo('\n').as_deref(), Some("enter"));
        assert_eq!(ascii_combo('ř'), None);
        // every printable ASCII character maps to a valid combo
        for c in (32u8..127).map(char::from) {
            let combo = ascii_combo(c).unwrap_or_else(|| panic!("no combo for {c:?}"));
            combo_frames(&combo).unwrap_or_else(|e| panic!("{c:?}: {e}"));
        }
    }

    #[test]
    fn deny_all_denies() {
        let v = Verdict { needs_confirmation: true, reasons: vec!["password field"] };
        assert!(!DenyAll.confirm(&ActionContext::new("type", "x"), &v));
    }
}
