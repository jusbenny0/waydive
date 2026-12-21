//! Pointer and keyboard through SendInput. Text goes in as unicode key
//! events, so no keyboard layout and no clipboard is involved.
//! SendInput cannot reach windows of elevated (administrator) programs
//! while waydive itself is not elevated (UIPI); such input is silently lost.

use waydive_core::controller::PResult;
use waydive_core::pointer::PointerIo;
use waydive_core::win::{absolute_coords, KeyEv};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

fn send(inputs: &[INPUT]) -> PResult<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize == inputs.len() {
        Ok(())
    } else {
        Err(format!("SendInput accepted {n} of {} events (input blocked, e.g. by a UAC prompt)", inputs.len()))
    }
}

fn key_input(e: KeyEv) -> INPUT {
    let (vk, scan, mut flags) = match e {
        KeyEv::Vk(v, ext, down) => {
            let mut f = KEYBD_EVENT_FLAGS(0);
            if ext {
                f |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                f |= KEYEVENTF_KEYUP;
            }
            (v, 0u16, f)
        }
        KeyEv::Unit(u, down) => (0, u, if down { KEYEVENTF_UNICODE } else { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP }),
    };
    flags |= KEYBD_EVENT_FLAGS(0);
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Key events with a short gap between presses (some apps drop bursts).
pub fn send_keys(ev: &[KeyEv]) -> PResult<()> {
    for chunk in ev.chunks(2) {
        let inputs: Vec<INPUT> = chunk.iter().map(|&e| key_input(e)).collect();
        send(&inputs)?;
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    Ok(())
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

pub fn cursor() -> PResult<(i64, i64)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.map_err(|e| format!("GetCursorPos: {e}"))?;
    Ok((p.x as i64, p.y as i64))
}

fn virtual_screen() -> (i64, i64, i64, i64) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN) as i64,
            GetSystemMetrics(SM_YVIRTUALSCREEN) as i64,
            GetSystemMetrics(SM_CXVIRTUALSCREEN) as i64,
            GetSystemMetrics(SM_CYVIRTUALSCREEN) as i64,
        )
    }
}

pub fn move_abs(x: i64, y: i64) -> PResult<()> {
    let (ax, ay) = absolute_coords(x, y, virtual_screen());
    send(&[mouse(ax, ay, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)])
}

/// For the shared closed loop (`pointer::move_to`): each step is sent as an
/// absolute move from the position just read, so pointer acceleration does
/// not matter, and a hand on the mouse still shows up as an unexpected position.
pub struct WinPointer;

impl PointerIo for WinPointer {
    fn position(&mut self) -> Result<(i64, i64), String> {
        cursor()
    }
    fn move_relative(&mut self, dx: i64, dy: i64) -> Result<(), String> {
        let (x, y) = cursor()?;
        move_abs(x + dx, y + dy)
    }
    fn settle(&mut self) {
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
}

pub fn buttons(button: &str) -> PResult<(MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS)> {
    Ok(match button {
        "left" => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        b => return Err(format!("unknown button {b}")),
    })
}

pub fn click_here(button: &str, count: u32) -> PResult<()> {
    let (down, up) = buttons(button)?;
    for i in 0..count.max(1) {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        send(&[mouse(0, 0, 0, down), mouse(0, 0, 0, up)])?;
    }
    Ok(())
}

/// Positive `amount` scrolls down, as on Linux (one notch = 120).
pub fn wheel(amount: i32) -> PResult<()> {
    send(&[mouse(0, 0, -amount * 120, MOUSEEVENTF_WHEEL)])
}
