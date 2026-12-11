# GPUI, GPUI Kit and the tray

What the new app (`crates/app`) relies on to draw its window and sit in the tray. Checked against crates.io and each project's source on 2026-12-10.

## Versions

| Crate       | Version   | Licence           | From                                                        |
| ----------- | --------- | ----------------- | ----------------------------------------------------------- |
| `gpui-kit`  | `=0.13.0` | Apache-2.0        | `longbridge/gpui-kit`, released weekly                      |
| `gpui-pre`  | `=0.3.16` | Apache-2.0        | a snapshot of Zed's GPUI (`zed@344bcda`), pinned by the Kit |
| `tray-icon` | `0.25`    | MIT OR Apache-2.0 | `tauri-apps/tray-icon`                                      |

GPUI needs Rust 1.100 or later. `rust-toolchain.toml` sets it for the whole workspace.

## Which GPUI this is

The spec asks for the `gpui` crate from crates.io with GPUI Kit. On 2026-12-10 those two cannot be combined:

- `gpui 0.3.0` was published on 2026-12-09 by Zed from `zed-industries/gpui`.
- GPUI Kit 0.13.0, published on 2026-12-07, is built on `gpui-pre =0.3.16` instead: weekly snapshots of the GPUI inside Zed's repository, published by GPUI Kit's maintainer. A view built with one crate's types cannot be used with the other's.
- GPUI Kit's `main` branch already depends on `gpui = "=0.3.0"`. No release carries it yet.

So the app depends on `gpui-kit = "=0.13.0"` alone. The Kit pins its GPUI to an exact version, so pinning the Kit pins GPUI. The app imports GPUI through the Kit (`use gpui_kit::...`), as the Kit's documentation asks, so moving to the Kit release built on `gpui 0.3.0` should be a version change in `crates/app/Cargo.toml` and no change to imports.

**To raise the version:** change both `gpui-kit` lines in `crates/app/Cargo.toml`, run `pnpm check`, and try the Windows build from CI. Before 1.0, any release may change the API.

## What the project relies on

- **`gpui_kit::application()`** picks the platform. `.with_assets(gpui_kit::assets::Assets)` supplies the icons controls draw. `gpui_kit::init(cx)` must run before a window opens.
- **`QuitMode::Explicit`** keeps the app running with no window. Without it, closing the last window quits on Windows.
- **Closing a window removes it.** Nothing is drawn while no window exists. `App::on_window_closed` reports it.
- **`gpui_kit::open_window` is asynchronous.** It returns a task, and the window exists on a later turn of the event loop. A second request made before then would open a second window unless the app remembers that one is on its way.
- **The window's content is wrapped in the Kit's `Root`,** which `gpui_kit::open_window` does. Kit controls need it.
- **`App::spawn`** runs a future on the main thread. That is how another thread's messages reach the window: the thread sends into an `async-channel`, and a spawned loop receives.
- **`App::background_spawn`** runs a future on another thread and returns a task the main thread can await. Saving a report does its file work there.
- **`App::open_with_system(path)`** opens a folder in the file manager.
- **`App::prompt_for_paths(PathPromptOptions)`** shows the OS's own folder or file picker and answers on a channel: `None` when it was cancelled. It takes no starting folder and no file-type filter, so the settings page's pickers have neither.
- **The clipboard takes text and pictures, not files.** `ClipboardEntry::ExternalPaths` is ignored when written, on Windows and macOS. Putting a file there is the core's own platform code (`docs/apis/clipboard.md`).
- **A file cannot be dragged out of the window.** On Windows an outgoing drag of files does nothing, so the system's drag is started by the core (`docs/apis/drag-out.md`). GPUI's `on_drag` is for drags that stay inside the window and is not used for this.
- **A drag is followed with the window's mouse events.** `canvas` records where an element was drawn, and `Window::on_mouse_event` registered while it is painted hears moves and releases wherever the pointer goes. The share panel's trim strip works this way; an element's own `on_mouse_move` stops when the pointer leaves it.
- **A plain button's selected look is not told to assistive technology,** so a test cannot read it either. A choice of one among several is wrapped in an element with a role and `aria_selected`.
- **A page scrolls its own content.** The window gives a page the space beside the sidebar and no scrolling, so a page can keep a part of itself, such as a save button, in view.
- **`Window::activate_window`** and `App::activate(true)` bring a window to the front.
- **On Windows GPUI embeds an app manifest** into the binary (per-monitor DPI, common controls 6). Its build script needs a resource compiler to do so. macOS has none by default, so the app crate cannot be checked for the Windows target from macOS.
- **A release build for Windows compiles shaders with `fxc.exe`,** from the Windows SDK. GitHub's Windows runners have it.

## A long list

How the library page (`crates/app/src/pages/library.rs`) shows thousands of cards:

- **`v_virtual_list(entity, id, sizes, build)`** takes every row's size up front and calls `build` with the range of rows in view, so only those are built. Rows may differ in height (a heading and a row of cards). It has no gap between rows; a row's own height includes its spacing.
- **`VirtualListScrollHandle`** kept in the view holds the scroll position across redraws, and `Scrollbar::vertical(&handle)` draws the bar.
- **A thumbnail is a `RenderImage`** made from BGRA bytes, as a video's picture is. The page holds at most 300 and drops the oldest with `App::drop_image`.
- **Icons**: `gpui_kit::assets::IconName` is the whole Lucide set. `gpui_kit::component::IconName` is the short list the controls themselves use.

## Showing a video

How a playback (`crates/app/src/player/playback.rs`) puts decoded pictures on screen:

- **Every picture is drawn by the renderer first** (`crates/render`), on the player's decoder thread, at no more than the window's size in the screen's pixels (`Window::viewport_size` times `Window::scale_factor`). What GPUI is handed is the frame the renderer read back.
- **A picture is an image made from memory.** `RenderImage::new` takes BGRA bytes wrapped in the `image` crate's RGBA type, and `img(Arc<RenderImage>)` draws it. GPUI uploads each new image to a texture of its own. There is no way to hand GPUI a texture that is already on the graphics card.
- **The old image must be dropped by hand.** `Window::drop_image` removes an image's texture; without it every picture stays in GPUI's texture store. The playback drops the picture it replaces in the same step that sets the new one. `App::drop_image` does the same from outside a draw.
- **`Window::request_animation_frame`** asks for the view to be drawn again on the screen's next refresh. The playback calls it on every draw while a video plays, and takes the picture that is due each time.
- **No refresh arrives while the window cannot be seen** (minimized, covered, or the screen locked, on macOS at least). Nothing that must keep going may hang on a draw: the player's clock runs on sound, not on draws.
- **`App::prompt_for_paths`** shows the system's file chooser. It cannot filter by file type; a chooser that can needs `rfd`.

## A window over a game

What the look-back window (`crates/app/src/look_back/`) relies on. **None of it has run on Windows**; the owner's check of the recorder (#90) is its first real run.

- **`WindowKind::PopUp`** opens a window above all others. On Windows GPUI gives it `WS_EX_TOPMOST` and `WS_EX_TOOLWINDOW`: always on top, and no button on the taskbar. With `titlebar: None` it has no title bar of the system's, so the window draws its own close button.
- **The window's own handle** comes from `Window`'s `HasWindowHandle` (`raw-window-handle` 0.6): `RawWindowHandle::Win32` holds the `HWND` the core's `platform` module needs to keep the window out of captures (`windows-look-back.md`). On macOS the handle is another kind and nothing is done.
- **`Window::remove_window`** closes a window from inside its own update; from outside, `AnyWindowHandle::update` reaches it. `App::on_window_closed` hears a window that went any other way (Alt+F4).
- **A slider's press and release are two events**, and its `Change` is delivered after the event is handled, before the next draw. A test that sends both inside one `update_window` draws in between and loses the press; send them in two.
- **A view's timer** (`cx.background_executor().timer`) runs on the test clock, so a test moves it with `advance_clock`.

## The player's keys, mouse and full screen

What the player (`crates/app/src/player/mod.rs`) leans on:

- **Keys go to the element that tracks the focus.** The player's root has `.track_focus(&handle)` and takes the keyboard with `window.focus(&handle, cx)` when a video opens. `capture_key_down` on it sees a key before the focused control inside it does, and `cx.stop_propagation()` keeps the key from that control. Without the capture, Space would also press the button last clicked.
- **A key's name** is `keystroke.key`: `space`, `left`, `pageup`, `delete`, `escape`, `,`, `.`, a digit or a letter. `keystroke.modifiers.control` is Ctrl.
- **An occluding element hides the ones behind it from the mouse**, its own parent included: `.occlude()` stops clicks, hover, moves and the wheel from reaching anything drawn earlier. So `on_mouse_move` and `on_scroll` on the player's root never fire once its children occlude; the listeners sit on each occluding layer instead.
- **A mouse move may arrive without the mouse moving,** when what is under a resting pointer changes. The player compares the position with the last one before it counts a move, so it does not depend on this either way.
- **A double click** is a click whose `ClickEvent::click_count()` is 2, after one whose count is 1.
- **The wheel** is `ScrollEvent::delta`: `ScrollDelta::Lines` from a wheel, `ScrollDelta::Pixels` from a touchpad. The player takes a positive `y` as up; nobody has turned a real wheel over it yet.
- **`Window::toggle_fullscreen`** and `Window::is_fullscreen` are the whole full-screen API.
- **There is no call that hides the pointer.** GPUI hides it by itself when a key that types a character is pressed and shows it again when the mouse moves (`CursorHideMode`, on by default). The player gets the same effect by handing the window a key press of its own (`f35`, with an empty character) through `Window::dispatch_event`, from `Window::defer` so that it runs after the draw. Nobody has seen this work on Windows yet.
- **A popup menu gives the keyboard back to its button** when it closes. The player's speed menu puts it back on the player itself in each entry's `on_click`.
- **`App::reveal_path(path)`** shows a file in the file manager, selected.
- **`Context::on_release`** runs when a view is dropped, with the app at hand. The player uses it to stop the sound when the window is closed on a playing video.

## The player's extras and the picture viewer

- **Where an element was drawn** is not something a view can ask for. The player's seek bar holds a `canvas` that fills it, whose prepaint closure writes its `Bounds` into a cell the view keeps; a mouse move is then turned into a place on the bar. An absolutely placed child with no `top`/`left` is laid out after its siblings, not over them, so the canvas is pinned with `.top_0().left_0()`.
- **`relative(fraction)`** as a `left` places a child at that share of its parent's width: the seek bar's ticks.
- **`RenderImage::size(0)`** is a picture's size in pixels.
- **The clipboard** is `App::write_to_clipboard(ClipboardItem { entries })`. An entry is text, a picture (`Image::from_bytes(ImageFormat::Png, bytes)`) or files (`ExternalPaths`). On Windows the files entry is skipped, which is why the picture viewer's Copy goes through the core there (`docs/apis/windows-clipboard.md`). On macOS an item with two entries has not been tried on the real pasteboard.
- **The test platform's clipboard** keeps the item as written: `TestAppContext::read_from_clipboard` gives every entry back.
- **Work started with `background_spawn` or `spawn` does not run in a test until the executor is driven** (`run_until_parked`). A test can look at the window between a click and that, which is how the viewer's thumbnail-then-picture order is tested.
- **`Window::blur`** gives up the keyboard, so the library page takes it again when the viewer closes.

## Testing

`gpui-kit`'s `test-support` feature, enabled for tests only, gives:

- `#[gpui_kit::test]` with a `&mut TestAppContext` argument: an app with no graphics card and a fake platform. `cx.run_until_parked()` runs everything that is ready, including spawned loops and pending window opens.
- `gpui_kit::test::TestWindowExt`: inside `cx.update_window`, `window.render_frame(cx)` draws a frame and `window.find("id")` returns a snapshot of the element with that id.
- `window.click("id", cx)`, `window.press("secondary-a", cx)` and `window.input(text, cx)` act as the mouse and keyboard do, with real hit testing: an element scrolled or pushed out of the window cannot be clicked. A Kit `Button` takes its id from `Button::new`.
- An `Input` given an `.id(...)` reports what it holds as `value()`; a `Switch` and a `Radio` report `checked()`.
- `cx.simulate_path_prompt_response(|_| Some(vec![path]))` answers the picker `prompt_for_paths` opened, and `cx.opened_path()` is what `open_with_system` was last given.
- `window.within("id")` narrows `find` and `click` to one element's children. `Label`s given a number as their id are found by that number inside it.
- A Kit `Label` reports its text as the snapshot's `value()`. Plain text in a `div` is not reported at all, so text a test must read goes in a `Label` with an `.id(...)`.
- A plain GPUI element is found by a test only if it has an `.id(...)` and ends with `.test_support()` (`gpui_kit::base::TestSupportExt`), which does nothing outside tests. Kit controls do this themselves.
- A page is reached by its name in the sidebar: `window.within(PAGES).find_by_label(name)` finds the Kit `SidebarMenuItem`, and a pointer press and release at the middle of its bounds clicks it (`window::testing::open_page`). `find_by_label` matches the accessibility name, which for a sidebar item, a `Button` and a popup menu's entry is its label.
- A Kit `Button`'s text is the snapshot's `label()`, not its `value()`.
- `window.scroll(id, delta, cx)` needs an observed element. A virtual list's own id is only a scope: scroll one of its rows' elements.
- **A task must not be woken from a thread the test does not run.** The test scheduler panics with "Your test is not deterministic" when, say, a watcher's thread sends into a channel a spawned task is waiting on. Such a thread sets a flag instead, and the view looks at it on a GPUI timer (`cx.background_executor().timer`), which tests move with `cx.executor().advance_clock`. Work started with `cx.background_spawn` is run by the test itself and is fine.
- The test clock knows nothing of other threads. A test that waits for one (the video decoder) draws, sleeps for real, and draws again.

Not covered by these tests: pixels, the real platform window, the tray.

## Tray

GPUI has no tray. `tray-icon` adds one:

- The icon must be created on the main thread after the event loop starts, which is inside `Application::run`'s callback.
- Clicks and menu choices arrive through process-wide handlers (`TrayIconEvent::set_event_handler`, `MenuEvent::set_event_handler`), called on the main thread from inside the OS's event handling. The app only forwards them into its channel there.
- `tray-icon` is held at the version Tauri locks (0.25). A newer one needs a newer GTK binding on Linux, only one of which may be linked, so Cargo would raise Tauri's whole stack to match. Raise it once the Tauri app is removed.
