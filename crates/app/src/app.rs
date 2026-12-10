//! The app's state on the main thread, and its one window.
//!
//! Everything that happens outside the window arrives here as an
//! [`AppEvent`]: the engine thread, the tray and a second launch all send
//! into one channel, and [`start`] handles them in order on the main thread.
//!
//! The status lives in an entity that exists with or without a window.
//! Pages observe it. Closing the window removes it, so nothing is drawn
//! until it is shown again; the app keeps running.

use async_channel::Receiver;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Global, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use recorder_core::engine::Status;

use crate::settings::SettingsStore;
use crate::tray::Tray;
use crate::window::{self, MainWindow};

/// Something that happened outside the window.
#[derive(Debug)]
pub enum AppEvent {
    /// The engine's status changed.
    Status(Status),
    /// Show the window, opening it if it is closed.
    ShowWindow,
    OpenRecordingsFolder,
    /// Exit now. Whatever was recording has already been stopped or saved.
    Quit,
}

struct Shell {
    status: Entity<Status>,
    window: WindowSlot,
    tray: Option<Tray>,
    settings: Entity<SettingsStore>,
}

impl Global for Shell {}

enum WindowSlot {
    Closed,
    /// Asked for; GPUI opens a window on a later turn of its loop.
    Opening,
    Open(AnyWindowHandle),
}

/// Sets up the app state, handles `events` for the life of the app, and
/// shows the window unless the app starts `hidden`.
pub fn start(
    status: Status,
    events: Receiver<AppEvent>,
    tray: Option<Tray>,
    settings: SettingsStore,
    hidden: bool,
    cx: &mut App,
) {
    let status = cx.new(|_| status);
    let settings = cx.new(|_| settings);
    cx.set_global(Shell {
        status,
        window: WindowSlot::Closed,
        tray,
        settings,
    });
    cx.on_window_closed(|cx, closed| {
        let shell = cx.global_mut::<Shell>();
        if matches!(shell.window, WindowSlot::Open(window) if window.window_id() == closed) {
            shell.window = WindowSlot::Closed;
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| handle(event, cx));
        }
    })
    .detach();
    if !hidden {
        show_window(cx);
    }
}

fn handle(event: AppEvent, cx: &mut App) {
    match event {
        AppEvent::Status(status) => {
            if let Some(tray) = &cx.global::<Shell>().tray {
                tray.show_status(&status);
            }
            cx.global::<Shell>()
                .status
                .clone()
                .update(cx, |current, cx| {
                    *current = status;
                    cx.notify();
                });
        }
        AppEvent::ShowWindow => show_window(cx),
        AppEvent::OpenRecordingsFolder => match recordings_folder(cx) {
            Some(folder) => cx.open_with_system(&folder),
            None => {
                log::warn!("no recordings folder is set");
                show_window(cx);
            }
        },
        AppEvent::Quit => cx.quit(),
    }
}

/// The recordings folder in the saved settings.
fn recordings_folder(cx: &App) -> Option<std::path::PathBuf> {
    cx.global::<Shell>().settings.read(cx).recordings_folder()
}

/// Brings the window to the front, opening it if it is closed.
pub fn show_window(cx: &mut App) {
    match cx.global::<Shell>().window {
        WindowSlot::Opening => {}
        WindowSlot::Open(window) => {
            let _ = window.update(cx, |_, window, cx| {
                window.activate_window();
                cx.activate(true);
            });
        }
        WindowSlot::Closed => open_window(cx),
    }
}

fn open_window(cx: &mut App) {
    let shell = cx.global::<Shell>();
    let (status, settings) = (shell.status.clone(), shell.settings.clone());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(460.), px(720.)),
            cx,
        ))),
        window_min_size: Some(size(px(400.), px(520.))),
        titlebar: Some(TitlebarOptions {
            title: Some(window::TITLE.into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        MainWindow::new(status, settings, window, cx)
    });
    cx.global_mut::<Shell>().window = WindowSlot::Opening;
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            cx.global_mut::<Shell>().window = match opened {
                Ok((window, _)) => {
                    cx.activate(true);
                    WindowSlot::Open(window)
                }
                Err(e) => {
                    log::error!("could not open the window: {e}");
                    WindowSlot::Closed
                }
            };
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use async_channel::Sender;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use recorder_core::game::DEADLOCK;
    use recorder_core::session::Phase;

    use super::*;
    use crate::pages::status::{MATCH_ID, NO_MATCH, PHASE};

    fn status(phase: Phase, match_id: Option<&str>) -> Status {
        Status::new(&DEADLOCK.name, phase, match_id.map(str::to_string), false)
    }

    /// Starts the app as `main` does, without a tray or an engine thread.
    /// The returned sender stands in for both.
    fn start_app(hidden: bool, cx: &mut TestAppContext) -> Sender<AppEvent> {
        let (events, received) = async_channel::unbounded();
        cx.update(|cx| {
            gpui_kit::init(cx);
            let settings = SettingsStore::detached(Default::default());
            start(Status::idle(), received, None, settings, hidden, cx);
        });
        cx.run_until_parked();
        events
    }

    fn send(events: &Sender<AppEvent>, event: AppEvent, cx: &mut TestAppContext) {
        events.send_blocking(event).unwrap();
        cx.run_until_parked();
    }

    /// The text of the element `id` in the app's one window.
    fn shown(id: &'static str, cx: &mut TestAppContext) -> String {
        let windows = cx.windows();
        assert_eq!(windows.len(), 1, "the app should have one window open");
        cx.update_window(windows[0], |_, window, cx| {
            window.render_frame(cx);
            window.find(id).value().map(str::to_string)
        })
        .unwrap()
        .unwrap_or_else(|| panic!("{id} shows no text"))
    }

    fn close_window(cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn the_window_shows_the_phase_in_words_and_no_match_while_idle(cx: &mut TestAppContext) {
        start_app(false, cx);

        assert_eq!(shown(PHASE, cx), "Waiting for a game");
        assert_eq!(shown(MATCH_ID, cx), NO_MATCH);
    }

    #[gpui_kit::test]
    fn the_window_follows_the_status_as_it_changes(cx: &mut TestAppContext) {
        let events = start_app(false, cx);

        let recording = status(Phase::Recording, Some("81038409"));
        send(&events, AppEvent::Status(recording), cx);

        assert_eq!(shown(PHASE, cx), "Recording match 81038409");
        assert_eq!(shown(MATCH_ID, cx), "81038409");

        send(
            &events,
            AppEvent::Status(status(Phase::GameRunning, None)),
            cx,
        );

        assert_eq!(shown(PHASE, cx), "Deadlock is running");
        assert_eq!(shown(MATCH_ID, cx), NO_MATCH);
    }

    #[gpui_kit::test]
    fn a_hidden_start_opens_no_window_until_asked(cx: &mut TestAppContext) {
        let events = start_app(true, cx);
        assert!(cx.windows().is_empty());

        send(&events, AppEvent::ShowWindow, cx);

        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn showing_the_window_again_does_not_open_a_second_one(cx: &mut TestAppContext) {
        let events = start_app(true, cx);

        // Twice before the window has opened, as a tray click and a second
        // launch can arrive together, and once more after it opened.
        events.send_blocking(AppEvent::ShowWindow).unwrap();
        send(&events, AppEvent::ShowWindow, cx);
        send(&events, AppEvent::ShowWindow, cx);

        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn closing_the_window_leaves_the_app_following_the_status(cx: &mut TestAppContext) {
        let events = start_app(false, cx);

        close_window(cx);
        assert!(cx.windows().is_empty());
        let recording = status(Phase::Recording, Some("81038409"));
        send(&events, AppEvent::Status(recording), cx);
        assert!(
            cx.windows().is_empty(),
            "a new status must not open the window"
        );

        send(&events, AppEvent::ShowWindow, cx);

        assert_eq!(shown(PHASE, cx), "Recording match 81038409");
    }

    #[gpui_kit::test]
    fn opening_the_recordings_folder_with_none_set_shows_the_window(cx: &mut TestAppContext) {
        let events = start_app(true, cx);

        send(&events, AppEvent::OpenRecordingsFolder, cx);

        assert_eq!(cx.windows().len(), 1);
    }
}
