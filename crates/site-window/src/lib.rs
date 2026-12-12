//! The web page inside a site window.
//!
//! The app opens a window of its own for a site (a web page drawn over a
//! GPUI window hides GPUI's own popovers, so it never shares the main
//! window) and this crate puts a webview in it:
//!
//! - [`SiteView`] is the webview: one profile folder per site, locked down,
//!   and never taking focus by itself.
//! - [`place`] keeps the window off screen and out of the taskbar, or brings
//!   it on screen without giving it focus.
//! - [`remote`] is how the driver, on its own thread, reaches the page and
//!   the window, which both belong to the main thread.
//!
//! This crate has no GPUI in it, so unlike the app it can be linted for
//! Windows from macOS. Its Windows-only code is in `windows.rs`: the
//! DevTools call and the window's place. Everywhere else the page opens and
//! can be used by hand, but cannot be driven. `docs/apis/webview2.md`
//! records what is relied on.

mod remote;
mod view;

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(not(windows))]
#[path = "other.rs"]
mod platform;

pub use remote::{PostHost, Remote, Request, remote};
pub use view::{SiteView, ViewError};

use raw_window_handle::HasWindowHandle;

/// Where a site window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Far off every screen and out of the taskbar, with its page still
    /// running as a visible page does.
    OffScreen,
    /// In the middle of the main screen, with a taskbar button.
    OnScreen,
}

/// True where the page can be driven. It takes WebView2.
pub const CAN_DRIVE: bool = cfg!(windows);

/// Moves a site window without giving it focus. False where that is not
/// possible (anywhere but Windows), and the caller shows the window its own
/// way.
pub fn place(window: &impl HasWindowHandle, placement: Placement) -> bool {
    platform::place(window, placement)
}
