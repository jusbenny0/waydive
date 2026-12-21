//! Diagnostics: every AT-SPI toplevel of the active window's app (role, name,
//! states, children, extents), e.g. while a context menu or dialog is open.
//! Usage: cargo run -p waydive-desktop --example toplevels
//! Turns the accessibility bus on if needed and restores it afterwards.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("this example uses AT-SPI/KWin/uinput and runs on Linux (KDE) only");
}

#[cfg(target_os = "linux")]
include!("linux/toplevels.rs");
