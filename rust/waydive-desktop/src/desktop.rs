//! One entry point for the binary, the same on every OS: the platform type,
//! the confirmation dialog, installed apps, user folders and the exit hook.

use waydive_core::controller::Confirmer;
use waydive_core::find::App;

#[cfg(target_os = "linux")]
pub use crate::linux::LinuxPlatform as DesktopPlatform;
#[cfg(windows)]
pub use crate::win::WindowsPlatform as DesktopPlatform;

/// Name of the desktop this build drives (for messages and guides).
pub const DESKTOP: &str = if cfg!(windows) { "windows" } else { "kde" };

pub fn new_platform() -> Result<DesktopPlatform, String> {
    DesktopPlatform::new().map_err(|e| e.to_string())
}

/// Dialog that asks the human; defaults to "no" (timeout, error, closed).
pub fn default_confirmer() -> Box<dyn Confirmer> {
    #[cfg(target_os = "linux")]
    return crate::linux::default_confirmer();
    #[cfg(windows)]
    return crate::win::default_confirmer();
}

pub fn installed_apps() -> Vec<App> {
    #[cfg(target_os = "linux")]
    return crate::apps::installed_apps();
    #[cfg(windows)]
    return crate::win::apps::installed_apps();
}

/// User folders as (key, path), keys as in `find::resolve_folder`.
pub fn user_dirs() -> Vec<(String, String)> {
    #[cfg(target_os = "linux")]
    return crate::apps::user_dirs();
    #[cfg(windows)]
    return waydive_core::win::known_folders(&home());
}

pub fn home() -> String {
    #[cfg(target_os = "linux")]
    return crate::apps::home();
    #[cfg(windows)]
    return std::env::var("USERPROFILE").unwrap_or_default();
}

/// Put back what the platform changed when the process is killed (Linux: the
/// accessibility switch on SIGTERM; Windows changes nothing global).
pub fn restore_on_exit() {
    #[cfg(target_os = "linux")]
    crate::atspi_tree::restore_on_sigterm();
}
