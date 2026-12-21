//! Top-level windows: the foreground one, the list, focusing (Win32).

use waydive_core::controller::{PResult, WindowInfo};
use waydive_core::geometry::Rect;
use waydive_core::win::{exe_name, is_popup_class, is_shell_window};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, GWL_EXSTYLE, GW_OWNER, SW_RESTORE, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

/// HWNDs travel as integers (`HWND` is a raw pointer and not `Send`).
pub fn hwnd(id: isize) -> HWND {
    HWND(id as *mut core::ffi::c_void)
}

pub fn id_of(h: HWND) -> isize {
    h.0 as isize
}

pub fn parse_id(id: &str) -> PResult<isize> {
    isize::from_str_radix(id.trim_start_matches("0x"), 16).map_err(|_| format!("bad window id {id:?}"))
}

pub fn title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn class(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid(h: HWND) -> u32 {
    let mut p = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
    p
}

/// `notepad.exe` for a process id ("" if it cannot be read, e.g. elevated).
pub fn exe_of(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok { exe_name(&String::from_utf16_lossy(&buf[..len as usize])) } else { String::new() }
    }
}

/// Visible frame in physical pixels (without the invisible resize border).
pub fn frame(h: HWND) -> Rect {
    let mut r = RECT::default();
    let ok = unsafe { DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32) }.is_ok();
    if !ok {
        let _ = unsafe { GetWindowRect(h, &mut r) };
    }
    Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64)
}

fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut c as *mut _ as *mut _, 4) }.is_ok() && c != 0
}

pub fn info(h: HWND) -> WindowInfo {
    let p = pid(h);
    WindowInfo { id: format!("{:x}", id_of(h)), title: title(h), wm_class: exe_of(p), pid: p, frame: frame(h) }
}

/// The window the user works in. An open context menu (`#32768`) belongs to
/// a window of the same process; that window is returned instead.
pub fn foreground() -> PResult<WindowInfo> {
    let h = unsafe { GetForegroundWindow() };
    if h.0.is_null() {
        return Err("no foreground window (locked screen or UAC prompt?)".into());
    }
    if is_popup_class(&class(h)) {
        let p = pid(h);
        if let Some(main) = top_levels().into_iter().find(|&w| pid(w) == p && !is_popup_class(&class(w))) {
            return Ok(info(main));
        }
    }
    Ok(info(h))
}

/// Visible, uncloaked top-level windows in Z order (front first).
pub fn top_levels() -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let v = unsafe { &mut *(l.0 as *mut Vec<isize>) };
        v.push(h.0 as isize);
        BOOL(1)
    }
    let mut all: Vec<isize> = Vec::new();
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut all as *mut _ as isize)) };
    all.into_iter().map(hwnd).filter(|&h| unsafe { IsWindowVisible(h) }.as_bool() && !cloaked(h)).collect()
}

/// Windows an app would show in the taskbar.
pub fn app_windows() -> Vec<WindowInfo> {
    top_levels()
        .into_iter()
        .filter(|&h| {
            let ex = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32;
            let owned = unsafe { GetWindow(h, GW_OWNER) }.is_ok_and(|o| !o.0.is_null());
            ex & WS_EX_TOOLWINDOW.0 == 0 && !owned
        })
        .map(info)
        .filter(|w| !is_shell_window(&class(hwnd(parse_id(&w.id).unwrap_or(0))), &w.wm_class, &w.title))
        .collect()
}

/// Open popup menus of a process (front first).
pub fn popups_of(pid_: u32) -> Vec<HWND> {
    top_levels().into_iter().filter(|&h| pid(h) == pid_ && is_popup_class(&class(h))).collect()
}

/// Bring a window to the front. Windows allows this only to the process
/// that owns the foreground input, so the call is made while this thread's
/// input is attached to the foreground window's thread (no keys are sent).
pub fn activate(id: isize) -> PResult<()> {
    let h = hwnd(id);
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let me = GetCurrentThreadId();
        let fg = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let attached = fg != 0 && fg != me && AttachThreadInput(me, fg, true).as_bool();
        let _ = SetForegroundWindow(h);
        let _ = BringWindowToTop(h);
        if attached {
            let _ = AttachThreadInput(me, fg, false);
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(150));
    if unsafe { GetForegroundWindow() } == h {
        Ok(())
    } else {
        Err("Windows did not let waydive bring the window to the front; click its taskbar button".into())
    }
}
