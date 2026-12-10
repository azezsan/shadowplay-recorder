//! The app's state on the main thread, and its one window.
//!
//! Everything that happens outside the window arrives here as an
//! [`AppEvent`]: the engine thread, the tray and a second launch all send
//! into one channel, and [`start`] handles them in order on the main thread.
//!
//! The status lives in an entity that exists with or without a window.
//! Pages observe it. Closing the window removes it, so nothing is drawn
//! until it is shown again; the app keeps running.

use std::path::PathBuf;

use async_channel::Receiver;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Global, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use recorder_core::activity::{Entry, Recent};
use recorder_core::engine::Status;

use crate::pages::activity::Report;
use crate::tray::Tray;
use crate::window::{self, MainWindow};

/// Something that happened outside the window.
#[derive(Debug)]
pub enum AppEvent {
    /// The engine's status changed.
    Status(Status),
    /// The app did something worth an activity entry.
    Activity(Entry),
    /// Show the window, opening it if it is closed.
    ShowWindow,
    OpenRecordingsFolder,
    /// Exit now. Whatever was recording has already been stopped or saved.
    Quit,
}

struct Shell {
    status: Entity<Status>,
    activity: Entity<Recent>,
    report: Entity<Report>,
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
    report: Report,
    hidden: bool,
    cx: &mut App,
) {
    let status = cx.new(|_| status);
    let activity = cx.new(|_| Recent::default());
    let report = cx.new(|_| report);
    cx.set_global(Shell {
        status,
        activity,
        report,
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
        AppEvent::Activity(entry) => {
            cx.global::<Shell>()
                .activity
                .clone()
                .update(cx, |activity, cx| {
                    activity.add(entry);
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
    let (status, activity, report) = (
        shell.status.clone(),
        shell.activity.clone(),
        shell.report.clone(),
    );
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
    let opening = gpui_kit::open_window(options, cx, |_, cx| {
        MainWindow::new(status, activity, report, cx)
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
    use std::fs;
    use std::path::Path;
    use std::time::SystemTime;

    use async_channel::Sender;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext};
    use recorder_core::activity::Level;
    use recorder_core::game::DEADLOCK;
    use recorder_core::report::ReportSource;
    use recorder_core::session::Phase;
    use tempfile::TempDir;

    use super::*;
    use crate::pages::activity::{ENTRIES, NO_ACTIVITY, REPORT_OUTCOME, SAVE_REPORT};
    use crate::pages::status::{MATCH_ID, NO_MATCH, PHASE};
    use crate::window::PAGES;

    /// The Activity page's place in the row of tabs.
    const ACTIVITY_TAB: usize = 1;

    fn status(phase: Phase, match_id: Option<&str>) -> Status {
        Status::new(&DEADLOCK.name, phase, match_id.map(str::to_string), false)
    }

    /// Starts the app as `main` does, without a tray or an engine thread.
    /// The returned sender stands in for both.
    fn start_app(hidden: bool, cx: &mut TestAppContext) -> Sender<AppEvent> {
        start_app_reporting_to(None, hidden, cx)
    }

    /// As [`start_app`], with a report that reads `folder`'s `logs` and
    /// `settings.json` and is saved into `folder` itself.
    fn start_app_reporting_to(
        folder: Option<&Path>,
        hidden: bool,
        cx: &mut TestAppContext,
    ) -> Sender<AppEvent> {
        let (events, received) = async_channel::unbounded();
        let source = ReportSource {
            log_folder: folder.map(|f| f.join("logs")).unwrap_or_default(),
            settings_file: folder.map(|f| f.join("settings.json")).unwrap_or_default(),
            app_version: "1.2.3".into(),
            system_version: "a test".into(),
            profile_folder: None,
        };
        let report = Report::new(source, folder.map(Path::to_path_buf));
        cx.update(|cx| {
            gpui_kit::init(cx);
            start(Status::idle(), received, None, None, report, hidden, cx);
        });
        cx.run_until_parked();
        events
    }

    fn did(level: Level, message: &str) -> AppEvent {
        AppEvent::Activity(Entry {
            time: SystemTime::now(),
            level,
            message: message.into(),
        })
    }

    /// Clicks the element `id`, inside the element `within` if one is given.
    fn click(within: Option<&'static str>, id: impl Into<ElementId>, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            match within {
                Some(scope) => window.within(scope).click(id, cx),
                None => window.click(id, cx),
            }
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// The message of the activity entry at `place`, the newest being 0.
    fn entry_shown(place: usize, cx: &mut TestAppContext) -> String {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let entry = window.within(ENTRIES).find(place);
            entry.value().map(str::to_string)
        })
        .unwrap()
        .unwrap_or_else(|| panic!("entry {place} shows no text"))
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

    #[gpui_kit::test]
    fn the_activity_page_lists_what_happened_newest_first(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        send(&events, did(Level::Info, "Deadlock started"), cx);
        send(
            &events,
            did(Level::Warning, "match 42 was not recorded"),
            cx,
        );

        click(Some(PAGES), ACTIVITY_TAB, cx);

        assert_eq!(entry_shown(0, cx), "match 42 was not recorded");
        assert_eq!(entry_shown(1, cx), "Deadlock started");
    }

    #[gpui_kit::test]
    fn the_activity_page_follows_new_entries_while_it_is_open(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        click(Some(PAGES), ACTIVITY_TAB, cx);
        assert_eq!(shown(NO_ACTIVITY, cx), "Nothing has happened yet.");

        send(&events, did(Level::Info, "recording match 42"), cx);

        assert_eq!(entry_shown(0, cx), "recording match 42");
    }

    #[gpui_kit::test]
    fn activity_from_while_the_window_was_closed_is_listed(cx: &mut TestAppContext) {
        let events = start_app(true, cx);
        send(&events, did(Level::Info, "match 42 recorded"), cx);

        send(&events, AppEvent::ShowWindow, cx);
        click(Some(PAGES), ACTIVITY_TAB, cx);

        assert_eq!(entry_shown(0, cx), "match 42 recorded");
    }

    #[gpui_kit::test]
    fn save_a_report_writes_a_zip_and_says_where(cx: &mut TestAppContext) {
        // The report is written on a real thread.
        cx.executor().allow_parking();
        let desktop = TempDir::new().unwrap();
        start_app_reporting_to(Some(desktop.path()), false, cx);
        click(Some(PAGES), ACTIVITY_TAB, cx);

        click(None, SAVE_REPORT, cx);

        let zips: Vec<String> = fs::read_dir(desktop.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(zips.len(), 1, "one report should be on the Desktop");
        assert!(zips[0].starts_with("recorder-report-") && zips[0].ends_with(".zip"));
        assert_eq!(
            shown(REPORT_OUTCOME, cx),
            format!("Saved {} to the Desktop.", zips[0])
        );
    }

    #[gpui_kit::test]
    fn save_a_report_without_a_desktop_says_so(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        start_app(false, cx);
        click(Some(PAGES), ACTIVITY_TAB, cx);

        click(None, SAVE_REPORT, cx);

        assert_eq!(
            shown(REPORT_OUTCOME, cx),
            "This computer has no Desktop folder."
        );
    }
}
