//! Native shell: a window hosting the web UI plus a tray / menu bar icon.
//! Windows (WebView2) and macOS (WKWebView) share one implementation on tao + wry;
//! other platforms run headless and print the UI URL.

use crate::manager::Manager;

pub struct Options {
    pub url: String,
    pub manager: Manager,
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub start_minimized: bool,
}

pub type OnExit = Box<dyn FnMut()>;

#[cfg(windows)]
mod caption;
#[cfg(any(windows, target_os = "macos"))]
mod desktop;
#[cfg(any(windows, target_os = "macos"))]
mod icon;
#[cfg(any(windows, target_os = "macos"))]
pub use desktop::Gui;

#[cfg(not(any(windows, target_os = "macos")))]
mod headless;
#[cfg(not(any(windows, target_os = "macos")))]
pub use headless::Gui;
