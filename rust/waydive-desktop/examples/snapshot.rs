//! Live check: print the element list of a window, like Python `observe`.
//! Usage: cargo run -p waydive-desktop --example snapshot [-- <kwin window id>]
//! Turns the accessibility bus on if needed and restores it afterwards.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("this example uses AT-SPI/KWin/uinput and runs on Linux (KDE) only");
}

#[cfg(target_os = "linux")]
include!("linux/snapshot.rs");
