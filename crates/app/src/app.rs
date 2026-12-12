//! The app's state on the main thread, and its one window.
//!
//! Everything that happens outside the window arrives here as an
//! [`AppEvent`]: the engine thread, the tray and a second launch all send
//! into one channel, and [`start`] handles them in order on the main thread.
//!
//! The status and the setup checklist live in entities that exist with or
//! without a window. Pages observe them. Closing the window removes it, so
//! nothing is drawn until it is shown again; the app keeps running.

use async_channel::Receiver;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Global, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use recorder_core::activity::{Entry, Recent};
use recorder_core::engine::Status;
use recorder_core::setup::Check;

use crate::library::LibraryFiles;
use crate::pages::activity::Report;
use crate::pages::setup::Checklist;
use crate::settings::SettingsStore;
use crate::tray::Tray;
use crate::update::{self, LiveStatus, Progress};
use crate::window::{self, MainWindow};

/// Something that happened outside the window.
#[derive(Debug)]
pub enum AppEvent {
    /// The engine's status changed.
    Status(Status),
    /// The app did something worth an activity entry.
    Activity(Entry),
    /// The setup checklist was checked and differs from the last one sent.
    Setup(Vec<Check>),
    /// An update attempt reached a new step.
    Update(Progress),
    /// Show the window, opening it if it is closed.
    ShowWindow,
    OpenRecordingsFolder,
    /// Play this video file in the player.
    PlayVideo(std::path::PathBuf),
    /// The engine followed games the settings do not list yet.
    GamesSeen(Vec<recorder_core::game::GameIdentity>),
    /// Exit now. Whatever was recording has already been stopped or saved.
    Quit,
    /// The notice for the Status page changed: the most important thing
    /// wrong with recording, or nothing.
    Notice(Option<recorder_core::notices::Notice>),
    /// The capture notice changed: why the screen is recorded in place of
    /// the chosen apps, or `None` when it no longer is.
    CaptureNotice(Option<String>),

    // Controller buttons (#87).
    /// A combination was pressed on a controller while a box of the Hotkeys
    /// page waited.
    ControllerButtons(recorder_core::controller::Combination),

    // Sharing (#49).
    /// Open the share panel on the newest video: the tray's "Share last".
    ShareLast,
    // Instant replay (#81).
    /// A clip was saved, or a save was refused or failed.
    Clip(recorder_core::engine::ClipNews),

    // Look back (#89).
    /// The engine said what the look-back window is to do.
    LookBack(recorder_core::look_back::News),
}

struct Shell {
    status: Entity<Status>,
    activity: Entity<Recent>,
    report: Entity<Report>,
    checklist: Entity<Checklist>,
    window: WindowSlot,
    tray: Option<Tray>,
    settings: Entity<SettingsStore>,
    library: LibraryFiles,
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
#[allow(clippy::too_many_arguments)]
pub fn start(
    status: Status,
    events: Receiver<AppEvent>,
    tray: Option<Tray>,
    settings: SettingsStore,
    library: LibraryFiles,
    report: Report,
    hidden: bool,
    cx: &mut App,
) {
    let status = cx.new(|_| status);
    let settings = cx.new(|_| settings);
    let activity = cx.new(|_| Recent::default());
    let report = cx.new(|_| report);
    let checklist = cx.new(|_| None);
    cx.set_global(Shell {
        status,
        activity,
        report,
        checklist,
        window: WindowSlot::Closed,
        tray,
        settings,
        library,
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
        AppEvent::Activity(entry) => {
            cx.global::<Shell>()
                .activity
                .clone()
                .update(cx, |activity, cx| {
                    activity.add(entry);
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
        AppEvent::Update(progress) => update::show(progress, cx),
        AppEvent::ShowWindow => show_window(cx),
        AppEvent::OpenRecordingsFolder => match recordings_folder(cx) {
            Some(folder) => cx.open_with_system(&folder),
            None => {
                log::warn!("no recordings folder is set");
                show_window(cx);
            }
        },
        AppEvent::PlayVideo(video) => {
            crate::player::play(crate::player::Video::at(video), cx);
            show_window(cx);
        }
        AppEvent::GamesSeen(games) => {
            cx.global::<Shell>()
                .settings
                .clone()
                .update(cx, |settings, cx| {
                    for game in &games {
                        settings.game_seen(game, cx);
                    }
                });
        }
        AppEvent::Quit => cx.quit(),
        AppEvent::Notice(notice) => crate::pages::status::ShownNotice::set(notice, cx),
        AppEvent::CaptureNotice(notice) => {
            cx.set_global(crate::pages::capture::CaptureNotice(notice));
        }
        AppEvent::ControllerButtons(combination) => {
            cx.set_global(crate::pages::hotkeys::PressedButtons(Some(combination)));
        }
        // Sharing (#49).
        AppEvent::ShareLast => {
            match recordings_folder(cx) {
                Some(folder) => crate::share::open_last(folder, cx),
                None => log::warn!("no recordings folder is set"),
            }
            show_window(cx);
        }
        // Instant replay (#81).
        AppEvent::Clip(news) => crate::pages::instant_replay::Confirmation::show(&news, cx),
        // Look back (#89).
        AppEvent::LookBack(news) => crate::look_back::handle(news, cx),
    }
}

/// The recordings folder in the saved settings.
pub(crate) fn recordings_folder(cx: &App) -> Option<std::path::PathBuf> {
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
    let (status, checklist, activity, report, settings, library) = (
        shell.status.clone(),
        shell.checklist.clone(),
        shell.activity.clone(),
        shell.report.clone(),
        shell.settings.clone(),
        shell.library.clone(),
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(window::SIZE.0), px(window::SIZE.1)),
            cx,
        ))),
        window_min_size: Some(size(px(window::LEAST_SIZE.0), px(window::LEAST_SIZE.1))),
        titlebar: Some(TitlebarOptions {
            title: Some(window::TITLE.into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        MainWindow::new(
            status, checklist, activity, report, settings, library, window, cx,
        )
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

// Posting (#53).
/// Whether a game is running, as the engine last said. A site's window
/// does not come up by itself meanwhile.
pub fn game_running(cx: &App) -> bool {
    cx.try_global::<Shell>()
        .is_some_and(|shell| shell.status.read(cx).phase != recorder_core::session::Phase::Idle)
}

// The temporary link (#58).
/// The library's files, whose index remembers the temporary links.
pub fn library_files(cx: &App) -> Option<LibraryFiles> {
    cx.try_global::<Shell>().map(|shell| shell.library.clone())
}

#[cfg(test)]
pub(crate) mod tests {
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
    use crate::pages::activity::{self, ENTRIES, NO_ACTIVITY, REPORT_OUTCOME, SAVE_REPORT};
    use crate::pages::setup::{self, SUMMARY};
    use crate::pages::status::{self, MATCH_ID, NO_MATCH, NOTICE, PHASE};
    use crate::pages::test_recording::{RECORD, RESULT, TestRecorder};
    use crate::pages::{games, instant_replay, library, settings};

    fn status(phase: Phase, match_id: Option<&str>) -> Status {
        Status::new(&DEADLOCK.name, phase, match_id.map(str::to_string), false)
    }

    /// Starts the app as `main` does, without a tray or an engine thread.
    /// The returned sender stands in for both.
    pub(crate) fn start_app(hidden: bool, cx: &mut TestAppContext) -> Sender<AppEvent> {
        start_app_reporting_to(None, hidden, cx)
    }

    /// As [`start_app`], with a report that reads `folder`'s `logs` and
    /// `settings.json` and is saved into `folder` itself.
    fn start_app_reporting_to(
        folder: Option<&Path>,
        hidden: bool,
        cx: &mut TestAppContext,
    ) -> Sender<AppEvent> {
        let settings = SettingsStore::detached(Default::default());
        start_app_with(settings, LibraryFiles::in_memory(), folder, hidden, cx)
    }

    /// Starts the app with these settings and library files. The report,
    /// if one is saved, goes into `desktop`.
    pub(crate) fn start_app_with(
        settings: SettingsStore,
        library: LibraryFiles,
        desktop: Option<&Path>,
        hidden: bool,
        cx: &mut TestAppContext,
    ) -> Sender<AppEvent> {
        let (events, received) = async_channel::unbounded();
        let source = ReportSource {
            log_folder: desktop.map(|f| f.join("logs")).unwrap_or_default(),
            settings_file: desktop.map(|f| f.join("settings.json")).unwrap_or_default(),
            app_version: "1.2.3".into(),
            system_version: "a test".into(),
            profile_folder: None,
        };
        let report = Report::new(source, desktop.map(Path::to_path_buf));
        cx.update(|cx| {
            gpui_kit::init(cx);
            start(
                Status::idle(),
                received,
                None,
                settings,
                library,
                report,
                hidden,
                cx,
            );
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

    /// Clicks the element `id`.
    pub(crate) fn click(id: impl Into<ElementId>, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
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

    pub(crate) fn send(events: &Sender<AppEvent>, event: AppEvent, cx: &mut TestAppContext) {
        events.send_blocking(event).unwrap();
        cx.run_until_parked();
    }

    /// The text of the element `id` in the app's one window.
    pub(crate) fn shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> String {
        let id = id.into();
        try_shown(id.clone(), cx).unwrap_or_else(|| panic!("{id} shows no text"))
    }

    /// The text of the element `id`, or `None` if the window does not show it.
    pub(crate) fn try_shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> Option<String> {
        let windows = cx.windows();
        assert_eq!(windows.len(), 1, "the app should have one window open");
        cx.update_window(windows[0], |_, window, cx| {
            window.render_frame(cx);
            let element = window.try_find(id)?;
            element.value().map(str::to_string)
        })
        .unwrap()
    }

    /// Brings `page` forward by a click on its name in the sidebar.
    pub(crate) fn open_page(page: &str, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window::testing::open_page(page, window, cx);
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
        open_page(status::PAGE, cx);

        assert_eq!(shown(PHASE, cx), "Waiting for a game");
        assert_eq!(shown(MATCH_ID, cx), NO_MATCH);
    }

    #[gpui_kit::test]
    fn the_window_follows_the_status_as_it_changes(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        open_page(status::PAGE, cx);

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
    fn the_status_page_shows_the_notice_while_something_is_wrong(cx: &mut TestAppContext) {
        use recorder_core::notices::Notice;
        let events = start_app(false, cx);
        open_page(status::PAGE, cx);
        assert_eq!(try_shown(NOTICE, cx), None, "nothing is wrong yet");

        let fallback = AppEvent::Notice(Some(Notice::EncoderFallback));
        send(&events, fallback, cx);
        assert_eq!(shown(NOTICE, cx), Notice::EncoderFallback.text());

        let down = Notice::RecorderDown {
            why: "The recorder process stopped by itself.".into(),
        };
        send(&events, AppEvent::Notice(Some(down)), cx);
        assert_eq!(
            shown(NOTICE, cx),
            "Nothing can be recorded right now. The recorder process stopped by itself."
        );

        send(&events, AppEvent::Notice(None), cx);
        assert_eq!(try_shown(NOTICE, cx), None);
    }

    #[gpui_kit::test]
    fn a_notice_from_before_the_window_opened_is_shown_in_it(cx: &mut TestAppContext) {
        use recorder_core::notices::Notice;
        let events = start_app(true, cx);
        let other = Notice::OtherRecorder {
            name: "Medal".into(),
        };
        send(&events, AppEvent::Notice(Some(other.clone())), cx);

        send(&events, AppEvent::ShowWindow, cx);
        open_page(status::PAGE, cx);

        assert_eq!(shown(NOTICE, cx), other.text());
    }

    #[gpui_kit::test]
    fn the_window_says_which_game_is_being_recorded(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        open_page(status::PAGE, cx);

        let recording = Status::new("Hollow Mole", Phase::Recording, None, false);
        send(&events, AppEvent::Status(recording), cx);

        assert_eq!(shown(PHASE, cx), "Recording Hollow Mole");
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
        open_page(status::PAGE, cx);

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

        open_page(activity::PAGE, cx);

        assert_eq!(entry_shown(0, cx), "match 42 was not recorded");
        assert_eq!(entry_shown(1, cx), "Deadlock started");
    }

    #[gpui_kit::test]
    fn the_activity_page_follows_new_entries_while_it_is_open(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        open_page(activity::PAGE, cx);
        assert_eq!(shown(NO_ACTIVITY, cx), "Nothing has happened yet.");

        send(&events, did(Level::Info, "recording match 42"), cx);

        assert_eq!(entry_shown(0, cx), "recording match 42");
    }

    #[gpui_kit::test]
    fn activity_from_while_the_window_was_closed_is_listed(cx: &mut TestAppContext) {
        let events = start_app(true, cx);
        send(&events, did(Level::Info, "match 42 recorded"), cx);

        send(&events, AppEvent::ShowWindow, cx);
        open_page(activity::PAGE, cx);

        assert_eq!(entry_shown(0, cx), "match 42 recorded");
    }

    #[gpui_kit::test]
    fn save_a_report_writes_a_zip_and_says_where(cx: &mut TestAppContext) {
        // The report is written on a real thread.
        cx.executor().allow_parking();
        let desktop = TempDir::new().unwrap();
        start_app_reporting_to(Some(desktop.path()), false, cx);
        open_page(activity::PAGE, cx);

        click(SAVE_REPORT, cx);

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
        open_page(activity::PAGE, cx);

        click(SAVE_REPORT, cx);

        assert_eq!(
            shown(REPORT_OUTCOME, cx),
            "This computer has no Desktop folder."
        );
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
    fn the_setup_page_has_a_test_recording_under_the_checks(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        cx.update(|cx| {
            cx.set_global(TestRecorder::new(|| {
                Err("The recorder found no video encoder.".into())
            }));
        });
        open_page(setup::PAGE, cx);
        let checks = vec![check("recorder", true, "The recorder is ready")];
        send(&events, AppEvent::Setup(checks), cx);

        click(RECORD, cx);

        assert_eq!(shown(RESULT, cx), "The recorder found no video encoder.");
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

    #[gpui_kit::test]
    fn the_window_opens_on_the_library(cx: &mut TestAppContext) {
        start_app(false, cx);

        assert_eq!(shown(library::MESSAGE, cx), library::NO_FOLDER);
    }

    #[gpui_kit::test]
    fn every_page_is_reached_from_the_sidebar(cx: &mut TestAppContext) {
        start_app(false, cx);
        // Each page, by its name in the sidebar and something only it shows.
        let pages: [(&str, &str); 8] = [
            (status::PAGE, PHASE),
            (setup::PAGE, SUMMARY),
            (activity::PAGE, NO_ACTIVITY),
            (settings::PAGE, settings::SAVE),
            (games::PAGE, games::NO_GAMES),
            (library::PAGE, library::MESSAGE),
            // Instant replay (#81).
            (instant_replay::PAGE, instant_replay::ON),
            // Posting (#53).
            (
                crate::pages::accounts::PAGE,
                crate::pages::accounts::SIGN_OUT_OF_ALL,
            ),
        ];

        for (page, sign) in pages {
            open_page(page, cx);

            let window = cx.windows()[0];
            let reached = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    window.try_find(sign).is_some_and(|sign| sign.visible())
                })
                .unwrap();
            assert!(reached, "the {page} page is not shown");
        }
    }

    #[gpui_kit::test]
    fn every_page_is_reached_in_the_smallest_window(cx: &mut TestAppContext) {
        start_app(false, cx);
        let window = cx.windows()[0];
        let (width, height) = window::LEAST_SIZE;
        cx.simulate_window_resize(window, size(px(width), px(height)));

        // The last page in the sidebar is the one a narrow window hid.
        open_page(games::PAGE, cx);

        assert_eq!(shown(games::NO_GAMES, cx), games::NO_GAMES_YET);

        // Instant replay (#81): the last page in the sidebar.
        open_page(instant_replay::PAGE, cx);

        let reached = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(instant_replay::ON).is_some()
            })
            .unwrap();
        assert!(reached, "the instant replay page is not shown");
    }
}
