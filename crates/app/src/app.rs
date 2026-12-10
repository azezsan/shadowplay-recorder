//! The app's state on the main thread, and its one window.
//!
//! Everything that happens outside the window arrives here as an
//! [`AppEvent`]: the engine thread, the tray and a second launch all send
//! into one channel, and [`start`] handles them in order on the main thread.
//!
//! The status and the setup checklist live in entities that exist with or
//! without a window. Pages observe them. Closing the window removes it, so
//! nothing is drawn until it is shown again; the app keeps running.

use std::path::PathBuf;

use async_channel::Receiver;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Global, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use recorder_core::engine::Status;
use recorder_core::setup::Check;

use crate::pages::setup::Checklist;
use crate::tray::Tray;
use crate::update::LiveStatus;
use crate::window::{self, MainWindow};

/// Something that happened outside the window.
#[derive(Debug)]
pub enum AppEvent {
    /// The engine's status changed.
    Status(Status),
    /// The setup checklist was checked and differs from the last one sent.
    Setup(Vec<Check>),
    /// Show the window, opening it if it is closed.
    ShowWindow,
    OpenRecordingsFolder,
    /// Exit now. Whatever was recording has already been stopped or saved.
    Quit,
}

struct Shell {
    status: Entity<Status>,
    checklist: Entity<Checklist>,
    window: WindowSlot,
    tray: Option<Tray>,
    recordings_folder: Option<PathBuf>,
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
    recordings_folder: Option<PathBuf>,
    hidden: bool,
    cx: &mut App,
) {
    let status = cx.new(|_| status);
    let checklist = cx.new(|_| None);
    cx.set_global(Shell {
        status,
        checklist,
        window: WindowSlot::Closed,
        tray,
        recordings_folder,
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
            if let Some(live) = cx.try_global::<LiveStatus>() {
                live.set(&status);
            }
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
        AppEvent::Setup(checks) => {
            cx.global::<Shell>()
                .checklist
                .clone()
                .update(cx, |current, cx| {
                    *current = Some(checks);
                    cx.notify();
                });
        }
        AppEvent::ShowWindow => show_window(cx),
        AppEvent::OpenRecordingsFolder => match cx.global::<Shell>().recordings_folder.clone() {
            Some(folder) => cx.open_with_system(&folder),
            None => {
                log::warn!("no recordings folder is set");
                show_window(cx);
            }
        },
        AppEvent::Quit => cx.quit(),
    }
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
    let (status, checklist) = (shell.status.clone(), shell.checklist.clone());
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
    let opening =
        gpui_kit::open_window(options, cx, |_, cx| MainWindow::new(status, checklist, cx));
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
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext};
    use recorder_core::game::DEADLOCK;
    use recorder_core::session::Phase;

    use super::*;
    use crate::pages::setup::{self, SUMMARY};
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
            start(Status::idle(), received, None, None, hidden, cx);
        });
        cx.run_until_parked();
        events
    }

    fn send(events: &Sender<AppEvent>, event: AppEvent, cx: &mut TestAppContext) {
        events.send_blocking(event).unwrap();
        cx.run_until_parked();
    }

    /// The text of the element `id` in the app's one window.
    fn shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> String {
        let id = id.into();
        try_shown(id.clone(), cx).unwrap_or_else(|| panic!("{id} shows no text"))
    }

    /// The text of the element `id`, or `None` if the window does not show it.
    fn try_shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> Option<String> {
        let windows = cx.windows();
        assert_eq!(windows.len(), 1, "the app should have one window open");
        cx.update_window(windows[0], |_, window, cx| {
            window.render_frame(cx);
            let element = window.try_find(id)?;
            element.value().map(str::to_string)
        })
        .unwrap()
    }

    /// Clicks the tab named `page`.
    fn open_page(page: &str, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let mut tabs = window.within(window::PAGES);
            let tab = tabs.find_by_label(page);
            let id = tab.path().last().unwrap().clone();
            tabs.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn check(id: &'static str, ready: bool, title: &str) -> Check {
        Check {
            id,
            ready,
            title: title.into(),
            help: (!ready).then(|| format!("How to fix {id}.")),
            steps: Vec::new(),
        }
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

    #[gpui_kit::test]
    fn the_setup_page_shows_the_checks_the_core_reports(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        open_page(setup::PAGE, cx);
        assert_eq!(shown(SUMMARY, cx), "Checking the setup…");

        // Whatever the core sends is shown: the window knows no check by name.
        let console_log = Check {
            steps: vec!["Open Steam.".into(), "Type -condebug.".into()],
            ..check(
                "console-log",
                false,
                "Deadlock is not writing its console log",
            )
        };
        let checks = vec![
            console_log,
            check("recordings-folder", true, "The recordings folder is set"),
            check("encoder", false, "No video encoder was found"),
        ];
        send(&events, AppEvent::Setup(checks), cx);

        assert_eq!(shown(SUMMARY, cx), "2 of 3 need attention");
        assert_eq!(
            shown(setup::title_id("console-log"), cx),
            "Deadlock is not writing its console log"
        );
        assert_eq!(shown(setup::state_id("console-log"), cx), "Needs attention");
        assert_eq!(
            shown(setup::help_id("console-log"), cx),
            "How to fix console-log."
        );
        assert_eq!(
            shown(setup::step_id("console-log", 1), cx),
            "1. Open Steam."
        );
        assert_eq!(
            shown(setup::step_id("console-log", 2), cx),
            "2. Type -condebug."
        );
        assert_eq!(
            shown(setup::title_id("recordings-folder"), cx),
            "The recordings folder is set"
        );
        assert_eq!(shown(setup::state_id("recordings-folder"), cx), "Ready");
        assert_eq!(try_shown(setup::help_id("recordings-folder"), cx), None);
        assert_eq!(
            shown(setup::title_id("encoder"), cx),
            "No video encoder was found"
        );
        assert_eq!(shown(setup::help_id("encoder"), cx), "How to fix encoder.");
    }

    #[gpui_kit::test]
    fn the_setup_page_follows_the_checks_until_all_are_ready(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        open_page(setup::PAGE, cx);
        let folder = |ready| check("recordings-folder", ready, "The recordings folder");
        send(&events, AppEvent::Setup(vec![folder(false)]), cx);
        assert_eq!(shown(SUMMARY, cx), "1 of 1 needs attention");

        send(&events, AppEvent::Setup(vec![folder(true)]), cx);

        assert_eq!(shown(SUMMARY, cx), "Ready to record");
        assert_eq!(shown(setup::state_id("recordings-folder"), cx), "Ready");
        assert_eq!(try_shown(setup::help_id("recordings-folder"), cx), None);
    }

    #[gpui_kit::test]
    fn the_setup_is_current_when_the_window_opens_later(cx: &mut TestAppContext) {
        let events = start_app(true, cx);
        let checks = vec![check("recordings-folder", true, "The recordings folder")];
        send(&events, AppEvent::Setup(checks), cx);

        send(&events, AppEvent::ShowWindow, cx);
        open_page(setup::PAGE, cx);

        assert_eq!(shown(SUMMARY, cx), "Ready to record");
    }
}
