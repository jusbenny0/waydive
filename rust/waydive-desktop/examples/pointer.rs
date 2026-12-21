//! Live check: move the pointer to a few points with the closed loop
//! (uinput moves, position from `kdotool getmouselocation`). No clicks.
//! Usage: cargo run -p waydive-desktop --example pointer [-- x,y x,y ...]

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("this example uses AT-SPI/KWin/uinput and runs on Linux (KDE) only");
}

#[cfg(target_os = "linux")]
include!("linux/pointer.rs");
