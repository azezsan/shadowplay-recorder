# WebView2 and wry

What the project relies on to show a site's own page in a site window and to drive it (ADR 0006). Read from the source of `wry` 0.57.2 and `webview2-com` 0.39.1, and checked against Microsoft's WebView2 reference on 2026-12-10. None of the Windows side has been run: agents work on macOS, where the same code opens a WKWebView that can be used by hand but not driven.

## Versions

| Crate          | Version   | Licence           | From                                        |
| -------------- | --------- | ----------------- | ------------------------------------------- |
| `wry`          | `=0.57.2` | Apache-2.0 OR MIT | `tauri-apps/wry`                            |
| `webview2-com` | `0.39`    | MIT               | `wravery/webview2-rs`, the binding wry uses |

Both are the versions Tauri 2.12 locks, so the workspace builds one WebView2 binding. `wry` is pinned exactly because `crates/site-window/src/windows.rs` takes wry's `ICoreWebView2` and calls it with `webview2-com`'s types: the two must be the same binding. wry 0.58 exists; raise both together once the Tauri app is gone. After adding or raising either, check that Tauri did not move: `git diff Cargo.lock | grep -A1 'name = "tauri"'`.

The **WebView2 Runtime** (Evergreen) is part of Windows 11 and is on "the vast majority" of Windows 10 devices, but Microsoft says to check for it. `SiteView::open` returns an error without it, and the window then says the page could not be opened. The spec's fallback for that case (file on the clipboard, site in the normal browser) belongs to the tickets that post.

## Where the code is

- `crates/site-window` (`recorder-site-window`): the webview, its lockdown, the DevTools call and the window's place. No GPUI, so `pnpm check` lints it for Windows from macOS.
- `crates/core/src/site_browser/cdp.rs`: the DevTools methods the driver uses.
- `crates/app/src/site_window.rs`: the GPUI window the webview sits in.

## What the project relies on

### The window

- **The webview is a child of a GPUI window** (`WebViewBuilder::build_as_child` with GPUI's `Window`, which gives a raw window handle). A child webview covers anything GPUI draws under it, which is why a site never shares the main window.
- **`WebContext::new(Some(folder))`** becomes WebView2's user data folder: cookies, cache, permissions and storage. One folder per site (`<data folder>/sites/<site name>`) is one browser profile per site, and is why a sign-in survives a restart. A folder can hold one session at a time; each folder in use is a separate set of browser processes.
- **`with_focused(false)`** stops wry calling `MoveFocus` when the page is created.
- **The window's place** is set with Win32 directly (`place` in `windows.rs`), because GPUI can neither move a window nor show one without activating it later on. Off screen is `(-20000, -20000)` with `WS_EX_TOOLWINDOW` set and `WS_EX_APPWINDOW` cleared, so there is no taskbar button and the page still runs as a visible page (a hidden or minimized page is throttled). On screen is the middle of the main work area with the styles swapped back. Both use `SetWindowPos` with `SWP_NOACTIVATE | SWP_SHOWWINDOW`. The window is hidden while the styles change, since the taskbar reads them when a window is shown.
- **`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`** makes the window black in recordings and streams.
- GPUI opens the window with `show: false` and `focus: false`; the Win32 call above is what first shows it.

### The lockdown

| Rule                  | How                                                                                                                                              |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| No dev tools          | `with_devtools(false)` sets `AreDevToolsEnabled` false, and `with_browser_accelerator_keys(false)` drops F12, Ctrl+Shift+C, printing and reload. |
| No downloads          | `with_download_started_handler` returning `false` cancels every `DownloadStarting`.                                                              |
| No permission prompt  | `with_permission_handler` answering `Deny` sets every `PermissionRequested` to denied.                                                           |
| No saved passwords    | `IsPasswordAutosaveEnabled(false)` on `ICoreWebView2Settings4`. False is also the default; it is set so the rule does not rest on a default.     |
| Nothing filled in     | `with_general_autofill_enabled(false)`. WebView2's default is true.                                                                              |
| No second window      | `with_new_window_req_handler` answering `Deny`. A new window would be a WebView2 window with none of these rules.                                |
| No page-to-app bridge | No IPC handler and no initialization script are set. The driver talks to the page only from outside, through DevTools.                           |

The browser is started with `--disk-cache-size=67108864`, so a profile's cache stays under 64 MB. Giving wry any browser argument replaces its own, so `windows.rs` repeats them (`--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`).

Copy, paste, cut, select all and undo keep working with the accelerator keys off; Microsoft's reference says they always do.

Open for the site tickets: a sign-in that needs a pop-up window (a "Continue with Google" button) is refused by the last rule. If a site's sign-in needs one, load the pop-up's address in the same page instead of allowing a window.

### Driving the page

`ICoreWebView2::CallDevToolsProtocolMethod(method, paramsJson, handler)` runs one DevTools protocol method on the page. No debug port is opened and nothing is injected.

- It must be called on the window's thread, and the handler runs on that thread later with the method's result object as JSON. The driver blocks, so it runs on a thread of its own and reaches the page through `recorder_site_window::Remote`.
- Calls "may be processed out of order", so the next call waits for the last one's handler. `Remote` does: each call blocks until its reply.
- An unknown method or bad JSON fails the call. Only the error's code is kept; its text may quote the call.

Methods the driver uses (`cdp.rs`):

| Method                           | For                                                                                        |
| -------------------------------- | ------------------------------------------------------------------------------------------ |
| `Page.navigate`                  | Going to an address.                                                                       |
| `Runtime.evaluate`               | Reading the page: its address, visible elements and their place, text, the signs.          |
| `DOM.setFileInputFiles`          | Attaching a file to a file input by its object id, without a file dialog.                  |
| `Input.dispatchMouseEvent`       | A click: moved, pressed, released at a point. The page sees a trusted event.               |
| `Input.dispatchKeyEvent`         | Typing, one key down and up per character, and select-all before it.                       |
| `Emulation.setUserAgentOverride` | Asking for `en-US` (`acceptLanguage`) with the browser's own user agent, before first use. |
| `Runtime.releaseObject`          | Letting go of the file input's object id.                                                  |
| `Network.getCookies`             | Whether a site's session cookie exists. Only cookie names are looked at (`session.rs`).    |
| `Network.clearBrowserCache`      | Emptying the cache after each post. Sign-ins are cookies and stay.                         |

- **Language:** wry sets the environment's language to the user's, so the override above is what makes labels English. It changes the `Accept-Language` header and `navigator.language`. It lasts for the page's DevTools session, so a page opened without the driver (a sign-in from the accounts page) is in the user's language.
- **Select-all** is sent as Ctrl+A with the `selectAll` editing command attached. Windows acts on the key, macOS on the command; the end-to-end test only proves the macOS half until CI runs it on Windows.
- **Text set by script is ignored** by the sites' editors, so nothing is ever typed with `Runtime.evaluate`.
- **Leaving a field** is `Runtime.evaluate` of `document.activeElement.blur()` (`Page::leave_field`): the browser sends the blur itself. Instagram is the first to need it (`docs/apis/instagram.md`).

### Closing, signing in and signing out

- `site_window::close` removes a site's GPUI window, which drops the webview. A driver's `Remote` then reports closed, and the post in it ends as cancelled.
- A sign-in is found by its cookie and a sign-out deletes the profile folder. `docs/apis/x.md` has the details for the first site.

## Tests

The driver's end-to-end tests (`crates/core/src/site_browser/upload_flow.rs`) send the same DevTools methods over a WebSocket to a headless Chromium, against a page served on loopback. That is the same engine and protocol as WebView2 but not WebView2 itself: `CallDevToolsProtocolMethod`, the window's place and the lockdown are only checked by hand on Windows.

The tests need a Chromium-family browser: Edge or Chrome where they are usually installed (the Windows CI runner has both), or Playwright's `chromium-headless-shell` in Playwright's cache, or the one named by `SITE_TEST_BROWSER`. Without one the tests fail and say so. The test browser is kept off the network (`KEEPS_OFF_THE_NETWORK` in `testing.rs`): every host but `127.0.0.1`, where the test pages are served, is made not to resolve, and its background calls (component updates, sync, metrics, pings, translation and optimisation hints, Media Router) are switched off.

To try a page by hand: `pnpm app:dev -- --site-window https://example.com`.
