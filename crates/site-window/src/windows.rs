//! What needs WebView2 or Win32 directly. See `docs/apis/webview2.md`.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings4;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, SPI_GETWORKAREA, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    WDA_EXCLUDEFROMCAPTURE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows::core::{HSTRING, Interface};
use wry::{WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use crate::Placement;

/// Far outside any arrangement of screens. Not -32000: Windows puts
/// minimized windows there and treats them as such.
const OFF_SCREEN: i32 = -20000;

/// Calls a DevTools protocol method on the page. `done` runs later on this
/// thread with the method's result as JSON.
pub fn call_devtools(
    webview: &wry::WebView,
    method: &str,
    params: &str,
    done: Box<dyn FnOnce(Result<String, String>)>,
) {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |error: windows::core::Result<()>, json: String| {
            // The error's own text may quote the call, so only its code is kept.
            done(error.map(|()| json).map_err(|e| format!("{}", e.code())));
            Ok(())
        },
    ));
    let called = unsafe {
        webview.webview().CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(params),
            &handler,
        )
    };
    if let Err(error) = called {
        // The handler was not taken, so `done` is still inside it and is
        // dropped unrun; the caller sees its reply channel close.
        log::warn!("DevTools call {method} was refused: {}", error.code());
    }
}

/// What the browser is started with. Setting any argument replaces wry's
/// own, so those are repeated: no "mini menu" and no SmartScreen. The
/// cache is capped, because the sites' caches grew to hundreds of MB in a
/// few days; a sign-in is not in the cache.
const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                                 --disk-cache-size=67108864";

/// No browser shortcuts: dev tools, printing, reload, find. Copy, paste and
/// select all are not among them. And a cache of at most 64 MB.
pub fn builder(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    builder
        .with_browser_accelerator_keys(false)
        .with_additional_browser_args(BROWSER_ARGUMENTS)
}

/// What wry's own options do not reach: no saved passwords.
pub fn lock_down(webview: &wry::WebView) {
    let result = unsafe {
        webview
            .webview()
            .Settings()
            .and_then(|settings| settings.cast::<ICoreWebView2Settings4>())
            .and_then(|settings| settings.SetIsPasswordAutosaveEnabled(false))
    };
    if let Err(error) = result {
        log::warn!("could not turn off saved passwords: {}", error.code());
    }
}

fn hwnd(window: &impl HasWindowHandle) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

pub fn place(window: &impl HasWindowHandle, placement: Placement) -> bool {
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    unsafe {
        // A taskbar button comes and goes only while the window is hidden.
        let _ = ShowWindow(hwnd, SW_HIDE);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let (tool, app) = (WS_EX_TOOLWINDOW.0, WS_EX_APPWINDOW.0);
        let (style, x, y) = match placement {
            Placement::OffScreen => ((style | tool) & !app, OFF_SCREEN, OFF_SCREEN),
            Placement::OnScreen => {
                let (x, y) = centred(hwnd);
                ((style | app) & !tool, x, y)
            }
        };
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
        // Shown, never activated: the window must not take focus from a game.
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .is_ok()
    }
}

/// The top left corner that centres the window on the main screen's work
/// area.
fn centred(hwnd: HWND) -> (i32, i32) {
    let mut area = RECT::default();
    let mut window = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let _ = GetWindowRect(hwnd, &mut window);
    }
    let (width, height) = (window.right - window.left, window.bottom - window.top);
    (
        area.left + ((area.right - area.left - width) / 2).max(0),
        area.top + ((area.bottom - area.top - height) / 2).max(0),
    )
}

/// A site window shows black in recordings and streams: it holds the user's
/// accounts.
pub fn hide_from_capture(window: &impl HasWindowHandle) {
    if let Some(hwnd) = hwnd(window)
        && let Err(error) = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }
    {
        log::warn!(
            "could not hide a site window from capture: {}",
            error.code()
        );
    }
}
