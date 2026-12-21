//! `Platform` for Windows 10/11: UI Automation for reading and element
//! actions, SendInput for pointer and keys (text as unicode key events),
//! GDI for screenshots, Win32 for windows, a system message box for
//! confirmations. Same MCP tools and safety rules as on Linux.
//!
//! Type-checked from Linux (`cargo check --target x86_64-pc-windows-gnu`);
//! not yet run on Windows. See README "Windows".

pub mod apps;
pub mod capture;
pub mod input;
pub mod uia;
pub mod wins;


use waydive_core::controller::{Capture, Confirmer, PResult, Platform, WindowInfo};
use waydive_core::geometry::WindowFrame;
use waydive_core::pointer::{move_to, LoopConfig};
use waydive_core::safety::{ActionContext, Verdict};
use waydive_core::tree::{flatten_with_popups, Limits, Node, Snapshot};
use waydive_core::win::{combo_events, text_events};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSSendMessageW};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MESSAGEBOX_RESULT, SW_SHOWNORMAL,
};
use windows::core::{HSTRING, PCWSTR};

pub struct WindowsPlatform {
    uia: Option<uia::Worker>,
}

impl WindowsPlatform {
    pub fn new() -> Result<Self, String> {
        // Physical pixels everywhere: UIA rectangles, cursor, capture.
        // Fails harmlessly if the awareness was already set (e.g. by a manifest).
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Ok(Self { uia: None })
    }

    fn uia(&mut self) -> PResult<&uia::Worker> {
        if self.uia.is_none() {
            self.uia = Some(uia::Worker::start()?);
        }
        Ok(self.uia.as_ref().unwrap())
    }

    pub fn move_pointer(&mut self, x: i64, y: i64) -> PResult<(i64, i64)> {
        move_to(&mut input::WinPointer, x, y, &LoopConfig::default())
    }
}

fn shell_open(target: &str) -> PResult<()> {
    let r = unsafe { ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(target), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // ShellExecute returns a value > 32 on success
    if r.0 as isize > 32 { Ok(()) } else { Err(format!("Windows could not open {target:?} (code {})", r.0 as isize)) }
}

impl Platform for WindowsPlatform {
    fn active_window(&mut self) -> PResult<WindowInfo> {
        wins::foreground()
    }

    fn snapshot(&mut self, win: &WindowInfo, max_nodes: usize) -> PResult<Snapshot> {
        let h = wins::parse_id(&win.id)?;
        let popups: Vec<isize> = wins::popups_of(win.pid).into_iter().map(wins::id_of).collect();
        let frame = win.frame;
        let (top, pops) = self.uia()?.call(move |u| u.read(h, &popups, frame))??;
        let wf = WindowFrame { frame, client_width: None, client_height: None };
        let limits = Limits { max_nodes, ..Default::default() };
        let (nodes, popup_nodes, truncated) = flatten_with_popups(&top, &pops, &wf, &limits);
        Ok(Snapshot {
            window_title: win.title.clone(),
            app: win.wm_class.trim_end_matches(".exe").trim_end_matches(".EXE").to_string(),
            nodes,
            frame: Some(wf),
            truncated,
            window_id: win.id.clone(),
            popup_nodes,
        })
    }

    fn do_default_action(&mut self, node: &Node) -> Option<String> {
        let h = node.handle.clone();
        self.uia().ok()?.call(move |u| u.default_action(&h)).ok().flatten()
    }

    fn grab_focus(&mut self, node: &Node) -> bool {
        let h = node.handle.clone();
        self.uia().ok().and_then(|w| w.call(move |u| u.focus(&h)).ok()).unwrap_or(false)
    }

    fn insert_text(&mut self, node: &Node, text: &str) -> bool {
        if !node.editable {
            return false;
        }
        let (h, t) = (node.handle.clone(), text.to_string());
        self.uia().ok().and_then(|w| w.call(move |u| u.set_value_if_empty(&h, &t)).ok()).unwrap_or(false)
    }

    fn click(&mut self, x: i64, y: i64, button: &str, count: u32) -> PResult<()> {
        input::buttons(button)?;
        self.move_pointer(x, y)?;
        input::click_here(button, count)
    }

    fn scroll(&mut self, x: i64, y: i64, amount: i32) -> PResult<()> {
        self.move_pointer(x, y)?;
        input::wheel(amount)
    }

    fn key(&mut self, combo: &str) -> PResult<()> {
        input::send_keys(&combo_events(combo)?)
    }

    fn type_ascii(&mut self, text: &str) -> PResult<()> {
        input::send_keys(&text_events(text))
    }

    /// No clipboard on Windows: unicode key events type any text directly,
    /// so nothing typed ends up in the clipboard history.
    fn paste(&mut self, text: &str, _terminal: bool) -> PResult<()> {
        input::send_keys(&text_events(text))
    }

    /// Only ids from `list_apps` (Start-menu shortcuts and a few built-ins)
    /// are started, by the shell, so no command line is built from input.
    fn launch(&mut self, id: &str) -> PResult<()> {
        let target = apps::target_of(id).ok_or_else(|| format!("no installed app with id {id:?}; list_apps shows the ids"))?;
        shell_open(&target)
    }

    fn open(&mut self, path: &str) -> PResult<()> {
        shell_open(path)
    }

    fn find_windows(&mut self, pattern: &str, by_class: bool) -> PResult<Vec<String>> {
        let re = regex::RegexBuilder::new(pattern).case_insensitive(true).build().map_err(|e| e.to_string())?;
        // back to front, so the last one is the frontmost (as with kdotool)
        let mut v: Vec<String> = wins::app_windows()
            .into_iter()
            .filter(|w| re.is_match(if by_class { &w.wm_class } else { &w.title }))
            .map(|w| w.id)
            .collect();
        v.reverse();
        Ok(v)
    }

    fn activate(&mut self, wid: &str) -> PResult<()> {
        wins::activate(wins::parse_id(wid)?)
    }

    fn list_windows(&mut self) -> PResult<Vec<WindowInfo>> {
        Ok(wins::app_windows())
    }

    fn screenshot(&mut self, win: &WindowInfo, max_side: Option<u32>) -> PResult<Capture> {
        let before = wins::foreground()?;
        let cap = capture::capture(win.frame, max_side)?;
        if wins::foreground()?.id != before.id {
            return Err("the foreground window changed during the screenshot; try again".into());
        }
        Ok(cap)
    }
}

/// A system message box: "No" is the default button, the timeout answers no,
/// only "Yes" allows the action. `WTSSendMessageW` gives the timeout.
pub struct MessageBoxConfirmer {
    pub timeout_s: u32,
}

impl Confirmer for MessageBoxConfirmer {
    fn confirm(&self, ctx: &ActionContext, verdict: &Verdict) -> bool {
        let title: Vec<u16> = "waydive: confirm action".encode_utf16().collect();
        let window = if ctx.window_title.is_empty() { "?" } else { &ctx.window_title };
        let text = format!(
            "waydive wants to:\n\n{}\n\nWindow: {}\nWhy you are asked: {}\n\nAllow once? (No in {} s)",
            ctx.description,
            window,
            verdict.reasons.join(", "),
            self.timeout_s
        );
        let msg: Vec<u16> = text.encode_utf16().collect();
        let mut session = 0u32;
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_err() {
            return false;
        }
        let mut answer = MESSAGEBOX_RESULT(0);
        let r = unsafe {
            WTSSendMessageW(
                None,
                session,
                PCWSTR(title.as_ptr()),
                (title.len() * 2) as u32,
                PCWSTR(msg.as_ptr()),
                (msg.len() * 2) as u32,
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
                self.timeout_s,
                &mut answer,
                true,
            )
        };
        r.is_ok() && answer == IDYES
    }
}

pub fn default_confirmer() -> Box<dyn Confirmer> {
    Box::new(MessageBoxConfirmer { timeout_s: 60 })
}

