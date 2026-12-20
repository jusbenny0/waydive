//! Virtual mouse + keyboard over uinput (replaces spawning `ydotool`).
//!
//! Needs write access to `/dev/uinput` (group `input`). Creating the device
//! makes a new input device appear on the desktop, so it is only done at
//! runtime, never in tests. Event sequences are built by pure functions that
//! are tested.

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, InputEvent, KeyCode, RelativeAxisCode};
use waydive_core::keys::combo_events;
use waydive_core::pointer::PointerIo;

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;
pub const REL_X: u16 = 0;
pub const REL_Y: u16 = 1;
pub const REL_WHEEL: u16 = 8;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;

/// (type, code, value) without the trailing SYN_REPORT.
pub type Ev = (u16, u16, i32);

pub fn button_code(name: &str) -> Option<u16> {
    match name {
        "left" => Some(BTN_LEFT),
        "right" => Some(BTN_RIGHT),
        "middle" => Some(BTN_MIDDLE),
        _ => None,
    }
}

/// One frame per inner Vec; each frame is followed by SYN_REPORT when sent.
pub fn click_frames(button: u16, count: u32) -> Vec<Vec<Ev>> {
    (0..count).flat_map(|_| [vec![(EV_KEY, button, 1)], vec![(EV_KEY, button, 0)]]).collect()
}

pub fn move_frame(dx: i64, dy: i64) -> Vec<Ev> {
    let mut f = Vec::new();
    if dx != 0 {
        f.push((EV_REL, REL_X, dx as i32));
    }
    if dy != 0 {
        f.push((EV_REL, REL_Y, dy as i32));
    }
    f
}

/// Positive amount scrolls down (wheel notches), as in the Python version.
pub fn scroll_frame(amount: i32) -> Vec<Ev> {
    vec![(EV_REL, REL_WHEEL, -amount)]
}

pub fn combo_frames(combo: &str) -> Result<Vec<Vec<Ev>>, String> {
    Ok(combo_events(combo)?.into_iter().map(|(c, down)| vec![(EV_KEY, c, i32::from(down))]).collect())
}

pub struct Uinput {
    dev: VirtualDevice,
}

impl Uinput {
    pub fn create() -> std::io::Result<Self> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for code in 1u16..=248 {
            keys.insert(KeyCode(code));
        }
        for b in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
            keys.insert(KeyCode(b));
        }
        let mut rel = AttributeSet::<RelativeAxisCode>::new();
        for r in [REL_X, REL_Y, REL_WHEEL] {
            rel.insert(RelativeAxisCode(r));
        }
        let dev = VirtualDevice::builder()?
            .name("waydive virtual input")
            .with_keys(&keys)?
            .with_relative_axes(&rel)?
            .build()?;
        Ok(Self { dev })
    }

    pub fn send(&mut self, frames: &[Vec<Ev>], gap: std::time::Duration) -> std::io::Result<()> {
        for f in frames {
            let evs: Vec<InputEvent> = f.iter().map(|&(t, c, v)| InputEvent::new(t, c, v)).collect();
            self.dev.emit(&evs)?; // emit appends SYN_REPORT
            if !gap.is_zero() {
                std::thread::sleep(gap);
            }
        }
        Ok(())
    }
}

/// Pointer I/O for the closed loop: uinput moves + a position source
/// (KWin over D-Bus, or `kdotool getmouselocation` as a fallback).
pub struct UinputPointer<'a, P: FnMut() -> Result<(i64, i64), String>> {
    pub dev: &'a mut Uinput,
    pub position: P,
    pub settle: std::time::Duration,
}

impl<P: FnMut() -> Result<(i64, i64), String>> PointerIo for UinputPointer<'_, P> {
    fn position(&mut self) -> Result<(i64, i64), String> {
        (self.position)()
    }
    fn move_relative(&mut self, dx: i64, dy: i64) -> Result<(), String> {
        self.dev.send(&[move_frame(dx, dy)], std::time::Duration::ZERO).map_err(|e| e.to_string())
    }
    fn settle(&mut self) {
        std::thread::sleep(self.settle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_click_is_two_press_release_pairs() {
        let f = click_frames(BTN_LEFT, 2);
        assert_eq!(f, vec![
            vec![(EV_KEY, BTN_LEFT, 1)], vec![(EV_KEY, BTN_LEFT, 0)],
            vec![(EV_KEY, BTN_LEFT, 1)], vec![(EV_KEY, BTN_LEFT, 0)],
        ]);
        assert_eq!(button_code("right"), Some(BTN_RIGHT));
        assert_eq!(button_code("x"), None);
    }

    #[test]
    fn move_and_scroll() {
        assert_eq!(move_frame(-50, 30), vec![(EV_REL, REL_X, -50), (EV_REL, REL_Y, 30)]);
        assert_eq!(move_frame(0, 5), vec![(EV_REL, REL_Y, 5)]);
        assert_eq!(scroll_frame(3), vec![(EV_REL, REL_WHEEL, -3)]);
    }

    #[test]
    fn ctrl_l_frames() {
        assert_eq!(combo_frames("ctrl+l").unwrap(), vec![
            vec![(EV_KEY, 29, 1)], vec![(EV_KEY, 38, 1)], vec![(EV_KEY, 38, 0)], vec![(EV_KEY, 29, 0)],
        ]);
        assert!(combo_frames("ctrl+nope").is_err());
    }
}
