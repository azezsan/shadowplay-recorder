//! Off Windows there is no WebView2: the page cannot be driven and the
//! window cannot be kept off screen.

use raw_window_handle::HasWindowHandle;

use crate::Placement;

pub const NOT_DRIVEN: &str = "the page can only be driven on Windows";

pub fn call_devtools(
    _webview: &wry::WebView,
    _method: &str,
    _params: &str,
    done: Box<dyn FnOnce(Result<String, String>)>,
) {
    done(Err(NOT_DRIVEN.to_string()));
}

pub fn builder(builder: wry::WebViewBuilder<'_>) -> wry::WebViewBuilder<'_> {
    builder
}

pub fn lock_down(_webview: &wry::WebView) {}

pub fn place(_window: &impl HasWindowHandle, _placement: Placement) -> bool {
    false
}

pub fn hide_from_capture(_window: &impl HasWindowHandle) {}
