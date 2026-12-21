//! Desktop access for Waydive. Linux: AT-SPI, KWin, uinput, Spectacle (KDE
//! Plasma 6 on Wayland). Windows: UI Automation, SendInput, GDI capture.
//! The binary only uses [`desktop`], which picks the platform at compile time.

pub mod desktop;
pub mod screenshot;

#[cfg(target_os = "linux")]
pub mod apps;
#[cfg(target_os = "linux")]
pub mod atspi_tree;
#[cfg(target_os = "linux")]
pub mod kde_actions;
#[cfg(target_os = "linux")]
pub mod kwin;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod uinput;

#[cfg(windows)]
pub mod win;
