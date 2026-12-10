//! The update controls: the app's version, the "Check for updates" button
//! and how the latest update attempt is going. They sit on the status page.
//!
//! The attempt itself, and the rule that it never installs while a game
//! runs, is `crate::update`; this view only starts one and shows its
//! [`Progress`].

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};

use crate::update::{self, Progress};

/// The element id of the app's version.
pub const VERSION: &str = "app-version";
/// The element id of the "Check for updates" button.
pub const CHECK_FOR_UPDATES: &str = "check-for-updates";
/// The element id of the line that says how the latest attempt is going.
/// Absent until an attempt was made.
pub const UPDATE_STATE: &str = "update-state";

/// How an attempt is going, in words. `None` before the first attempt.
fn words(progress: &Progress) -> Option<String> {
    Some(match progress {
        Progress::NotChecked => return None,
        Progress::Checking => "Checking for updates…".into(),
        Progress::Downloading { version } => format!("Downloading version {version}…"),
        Progress::UpToDate => "You have the latest version.".into(),
        Progress::Waiting { version } => {
            format!("Version {version} is waiting for the game to close, then it installs.")
        }
        Progress::Installing { version } => {
            format!("Installing version {version}. The app restarts.")
        }
        Progress::Failed { reason } => format!("Could not update: {reason}."),
    })
}

pub struct UpdateControls {
    progress: Entity<Progress>,
    _progress_changed: Subscription,
}

impl UpdateControls {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let progress = update::progress(cx);
        let _progress_changed = cx.observe(&progress, |_, _, cx| cx.notify());
        Self {
            progress,
            _progress_changed,
        }
    }
}

impl Render for UpdateControls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = self.progress.read(cx);
        let muted = cx.theme().muted_foreground;
        let colour = match progress {
            Progress::Failed { .. } => cx.theme().danger,
            _ => muted,
        };
        let state = words(progress).map(|state| {
            Label::new(state)
                .id(UPDATE_STATE)
                .text_sm()
                .text_color(colour)
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Label::new(concat!("Version ", env!("CARGO_PKG_VERSION")))
                            .id(VERSION)
                            .text_sm()
                            .text_color(muted),
                    )
                    .child(
                        Button::new(CHECK_FOR_UPDATES)
                            .label("Check for updates")
                            .outline()
                            .loading(progress.busy())
                            .on_click(|_, _, cx| update::check_from_window(cx)),
                    ),
            )
            .children(state)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_channel::Sender;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use recorder_core::engine::Status;
    use recorder_core::game::DEADLOCK;
    use recorder_core::report::ReportSource;
    use recorder_core::session::Phase;

    use super::*;
    use crate::app::{self, AppEvent};
    use crate::pages::activity::Report;
    use crate::settings::SettingsStore;
    use crate::update::LiveStatus;
    use crate::update::testing::{FakeRelease, updates};

    /// The app as `main` starts it, with its window open on the status
    /// page, an updater that finds `release`, and no tray or engine thread.
    struct Fixture {
        /// Stands in for the engine thread and the update thread.
        events: Sender<AppEvent>,
        /// How often an update asked the app to quit.
        quits: Arc<AtomicUsize>,
    }

    impl Fixture {
        fn new(release: FakeRelease, cx: &mut TestAppContext) -> Self {
            let (events, received) = async_channel::unbounded();
            let quits = Arc::new(AtomicUsize::new(0));
            let (report_to, counted) = (events.clone(), quits.clone());
            let report = Report::new(
                ReportSource {
                    log_folder: PathBuf::new(),
                    settings_file: PathBuf::new(),
                    app_version: "1.2.3".into(),
                    system_version: "a test".into(),
                    profile_folder: None,
                },
                None,
            );
            cx.update(|cx| {
                gpui_kit::init(cx);
                // As `update::start`, with the fake updater.
                let status = LiveStatus::default();
                cx.set_global(status.clone());
                cx.set_global(updates(
                    release,
                    status,
                    move |progress| {
                        let _ = report_to.send_blocking(AppEvent::Update(progress));
                    },
                    move || {
                        counted.fetch_add(1, Ordering::SeqCst);
                    },
                ));
                let settings = SettingsStore::detached(Default::default());
                let library = crate::library::LibraryFiles::in_memory();
                app::start(
                    Status::idle(),
                    received,
                    None,
                    settings,
                    library,
                    report,
                    false,
                    cx,
                );
            });
            cx.run_until_parked();
            // The update controls are on the status page.
            crate::app::tests::open_page(crate::pages::status::PAGE, cx);
            Self { events, quits }
        }

        fn send(&self, event: AppEvent, cx: &mut TestAppContext) {
            self.events.send_blocking(event).unwrap();
            cx.run_until_parked();
        }

        /// What the update thread sends when an attempt reaches a step.
        fn reach(&self, progress: Progress, cx: &mut TestAppContext) {
            self.send(AppEvent::Update(progress), cx);
        }

        fn click_check_for_updates(&self, cx: &mut TestAppContext) {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click(CHECK_FOR_UPDATES, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }

        /// The text of the element `id`, or `None` if it is not drawn.
        fn shown(&self, id: &'static str, cx: &mut TestAppContext) -> Option<String> {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let element = window.try_find(id)?;
                element.value().map(str::to_string)
            })
            .unwrap()
        }

        fn state(&self, cx: &mut TestAppContext) -> Option<String> {
            self.shown(UPDATE_STATE, cx)
        }

        fn quits(&self) -> usize {
            self.quits.load(Ordering::SeqCst)
        }
    }

    fn version() -> String {
        "0.2.0".into()
    }

    #[gpui_kit::test]
    fn the_window_shows_the_apps_version(cx: &mut TestAppContext) {
        let app = Fixture::new(FakeRelease::none(), cx);

        let shown = app.shown(VERSION, cx).unwrap();

        // The version is the workspace's, whatever it is today.
        let number = shown.strip_prefix("Version ").expect(&shown);
        let parts: Vec<&str> = number.split('.').collect();
        assert_eq!(parts.len(), 3, "{shown}");
        assert!(
            parts.iter().all(|part| part.parse::<u32>().is_ok()),
            "{shown}"
        );
        assert_eq!(app.state(cx), None, "nothing was checked yet");
    }

    #[gpui_kit::test]
    fn each_state_of_an_update_is_shown_in_words(cx: &mut TestAppContext) {
        let app = Fixture::new(FakeRelease::none(), cx);
        let steps = [
            (Progress::Checking, "Checking for updates…"),
            (
                Progress::Downloading { version: version() },
                "Downloading version 0.2.0…",
            ),
            (
                Progress::Waiting { version: version() },
                "Version 0.2.0 is waiting for the game to close, then it installs.",
            ),
            (
                Progress::Installing { version: version() },
                "Installing version 0.2.0. The app restarts.",
            ),
            (Progress::UpToDate, "You have the latest version."),
            (
                Progress::Failed {
                    reason: "could not check for updates: no network".into(),
                },
                "Could not update: could not check for updates: no network.",
            ),
        ];

        for (step, words) in steps {
            app.reach(step, cx);

            assert_eq!(app.state(cx).as_deref(), Some(words));
        }
    }

    #[gpui_kit::test]
    fn check_for_updates_checks_now_and_says_the_app_is_up_to_date(cx: &mut TestAppContext) {
        let app = Fixture::new(FakeRelease::none(), cx);

        app.click_check_for_updates(cx);

        assert_eq!(
            app.state(cx).as_deref(),
            Some("You have the latest version.")
        );
        assert_eq!(app.quits(), 0);
    }

    #[gpui_kit::test]
    fn check_for_updates_installs_a_newer_version_and_restarts(cx: &mut TestAppContext) {
        let app = Fixture::new(FakeRelease::newer(), cx);

        app.click_check_for_updates(cx);

        assert_eq!(
            app.state(cx).as_deref(),
            Some("Installing version 0.2.0. The app restarts.")
        );
        assert_eq!(app.quits(), 1);
    }

    #[gpui_kit::test]
    fn check_for_updates_during_a_match_waits_for_the_game_to_close(cx: &mut TestAppContext) {
        let app = Fixture::new(FakeRelease::newer(), cx);
        let recording = Status::new(
            &DEADLOCK.name,
            Phase::Recording,
            Some("81038409".into()),
            false,
        );
        app.send(AppEvent::Status(recording), cx);

        app.click_check_for_updates(cx);

        assert_eq!(
            app.state(cx).as_deref(),
            Some("Version 0.2.0 is waiting for the game to close, then it installs.")
        );
        assert_eq!(app.quits(), 0, "the app must keep recording");
    }

    #[gpui_kit::test]
    fn a_failed_check_says_why(cx: &mut TestAppContext) {
        let release = FakeRelease {
            download_fails: true,
            ..FakeRelease::newer()
        };
        let app = Fixture::new(release, cx);

        app.click_check_for_updates(cx);

        assert_eq!(
            app.state(cx).as_deref(),
            Some("Could not update: could not download version 0.2.0: the download broke (test).")
        );
    }

    #[gpui_kit::test]
    fn a_click_while_an_update_is_under_way_starts_no_second_one(cx: &mut TestAppContext) {
        let app = Fixture::new(FakeRelease::newer(), cx);
        app.reach(Progress::Downloading { version: version() }, cx);

        app.click_check_for_updates(cx);

        assert_eq!(app.state(cx).as_deref(), Some("Downloading version 0.2.0…"));
        assert_eq!(app.quits(), 0);
    }
}
