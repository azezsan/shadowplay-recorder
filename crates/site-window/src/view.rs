//! The webview in a site window.

use std::fmt;
use std::path::Path;

use raw_window_handle::HasWindowHandle;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PermissionResponse, Rect, WebContext, WebView, WebViewBuilder};

use crate::platform;

/// Why a site's page could not be opened. On Windows the usual reason is
/// that the WebView2 runtime is missing.
#[derive(Debug)]
pub struct ViewError(String);

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ViewError {}

/// A site's page, filling its window.
///
/// It is locked down: no dev tools or browser shortcuts, no downloads, every permission a page
/// asks for is refused, nothing is filled in or saved for the user, and a
/// page cannot open a second window. Nothing of the app's is put into the
/// page, so there is no bridge from the page to the app.
pub struct SiteView {
    // Dropped before the context it was built from.
    webview: WebView,
    _context: WebContext,
}

impl SiteView {
    /// Puts a webview in `window`, `width` by `height` in the window's own
    /// (unscaled) pixels, with its sign-in and cache in `profile_folder`.
    /// The page is blank until it is sent somewhere.
    pub fn open(
        window: &impl HasWindowHandle,
        profile_folder: &Path,
        (width, height): (f64, f64),
    ) -> Result<Self, ViewError> {
        std::fs::create_dir_all(profile_folder)
            .map_err(|e| ViewError(format!("cannot make the site's profile folder: {e}")))?;
        let mut context = WebContext::new(Some(profile_folder.to_path_buf()));
        let builder = platform::builder(WebViewBuilder::new_with_web_context(&mut context))
            .with_bounds(bounds(width, height))
            .with_focused(false)
            .with_devtools(false)
            .with_clipboard(false)
            .with_general_autofill_enabled(false)
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
        let webview = builder
            .build_as_child(window)
            .map_err(|e| ViewError(e.to_string()))?;
        platform::lock_down(&webview);
        platform::hide_from_capture(window);
        Ok(Self {
            webview,
            _context: context,
        })
    }

    /// Sends the page to `address`, as typing it into a browser would. A
    /// driven post goes there with a step instead.
    pub fn load(&self, address: &str) {
        if let Err(error) = self.webview.load_url(address) {
            log::warn!("could not load a site's page: {error}");
        }
    }

    /// Keeps the page filling its window after the window changed size.
    pub fn resize(&self, width: f64, height: f64) {
        if let Err(error) = self.webview.set_bounds(bounds(width, height)) {
            log::warn!("could not resize a site's page: {error}");
        }
    }

    /// Calls a DevTools protocol method on the page, with `params` as JSON.
    /// `done` runs later on this thread with the result as JSON; if the call
    /// cannot be made it is dropped without running.
    pub fn call_devtools(
        &self,
        method: &str,
        params: &str,
        done: Box<dyn FnOnce(Result<String, String>)>,
    ) {
        platform::call_devtools(&self.webview, method, params, done);
    }
}

fn bounds(width: f64, height: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(width, height).into(),
    }
}
