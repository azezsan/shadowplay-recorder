//! The app updating itself: checks GitHub Releases in the background, or
//! when asked, and installs a newer version while no game runs.
//!
//! When and in what order is `recorder_core::update`: this module supplies
//! the operations with Velopack ([`VelopackUpdater`]) and the two things the
//! core's rules need from the app, the live status ([`LiveStatus`]) and a way
//! to quit. Only a copy installed by the Setup updates; a development build
//! or a bare exe is told it cannot. What is relied on from Velopack is in
//! `docs/apis/velopack.md`.
//!
//! Every attempt reports how far it is as a [`Progress`], which reaches the
//! main thread as an [`AppEvent::Update`] and is kept in one entity
//! ([`progress`]) for the window's update controls (`pages::update`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use async_channel::Sender;
use gpui_kit::{App, AppContext, Entity, Global};
use recorder_core::engine::Status;
use recorder_core::update::{self, FIRST_CHECK_DELAY, Outcome, Updater, next_attempt_after};
use velopack::sources::GithubSource;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, VelopackApp};

use crate::app::AppEvent;
use crate::engine::EngineRequest;

/// The repository whose GitHub Releases carry the app's packages.
const RELEASES_REPOSITORY: &str = "https://github.com/azezsan/shadowplay-recorder";

/// The file in the app's data folder that marks a restart into an update,
/// so that it starts in the tray.
pub const RELAUNCH_MARKER: &str = "relaunched-after-update";

/// Runs what Velopack needs at the very start of `main`, before anything
/// else: the Setup, an update and the uninstaller each start the app with an
/// argument of their own and expect it to exit at once, which this does.
/// A normal launch returns straight away.
pub fn startup() {
    VelopackApp::build()
        // A downloaded update waits for the core's rules like any other;
        // the next attempt finds it on disk and installs it.
        .set_auto_apply_on_startup(false)
        .run();
}

/// Starts the background update loop and leaves two globals for the rest of
/// the app: the [`LiveStatus`] its event handler keeps current, and the
/// [`Updates`] a "Check for updates" control asks.
pub fn start(
    engine: mpsc::Sender<EngineRequest>,
    events: Sender<AppEvent>,
    relaunch_marker: Option<PathBuf>,
    cx: &mut App,
) {
    let status = LiveStatus::default();
    let report = {
        let events = events.clone();
        move |progress| {
            let _ = events.send_blocking(AppEvent::Update(progress));
        }
    };
    let quit = move || {
        // As the tray's Quit: the engine ends what it is doing first. If
        // its thread is gone nothing can be recording.
        if engine.send(EngineRequest::Quit).is_err() {
            let _ = events.send_blocking(AppEvent::Quit);
        }
    };
    let updates = Updates::new(
        status.clone(),
        relaunch_marker,
        Box::new(report),
        Box::new(quit),
    );
    updates.start_background();
    cx.set_global(status);
    cx.set_global(updates);
}

/// The engine's latest status, readable from any thread. The app's event
/// handler writes each new status into the one set as a global; the update
/// thread reads it to ask the core whether an update may install now.
#[derive(Clone, Default)]
pub struct LiveStatus(Arc<Mutex<Option<Status>>>);

impl Global for LiveStatus {}

impl LiveStatus {
    pub fn set(&self, status: &Status) {
        *self.0.lock().unwrap() = Some(status.clone());
    }

    /// Whether the core's rule allows installing now. Before the first
    /// status arrives the engine is idle.
    pub fn may_install(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(update::may_install)
    }
}

/// How far the latest update attempt is, for the window to show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Progress {
    /// No attempt was made since the app started.
    #[default]
    NotChecked,
    Checking,
    Downloading {
        version: String,
    },
    UpToDate,
    /// A newer version exists and installs once the game has closed.
    Waiting {
        version: String,
    },
    /// The update is being installed; the app is about to restart.
    Installing {
        version: String,
    },
    /// The reason is a sentence fragment.
    Failed {
        reason: String,
    },
}

impl Progress {
    /// Whether an attempt is under way.
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Installing { .. }
        )
    }
}

/// Holds the entity [`progress`] returns.
struct Shown(Entity<Progress>);

impl Global for Shown {}

/// The progress of the latest update attempt, as an entity the window's
/// update controls observe. It exists from its first use, with or without
/// a window.
pub fn progress(cx: &mut App) -> Entity<Progress> {
    if let Some(shown) = cx.try_global::<Shown>() {
        return shown.0.clone();
    }
    let shown = cx.new(|_| Progress::default());
    cx.set_global(Shown(shown.clone()));
    shown
}

/// Records what an attempt reported, on the main thread.
pub fn show(reported: Progress, cx: &mut App) {
    progress(cx).update(cx, |shown, cx| {
        *shown = reported;
        cx.notify();
    });
}

/// Checks for an update now because the player asked in the window, and
/// installs it under the core's rules. Does nothing while an attempt is
/// under way.
pub fn check_from_window(cx: &mut App) {
    if progress(cx).read(cx).busy() {
        return;
    }
    let Some(updates) = cx.try_global::<Updates>().cloned() else {
        return;
    };
    // Shown at once, so a second click finds the attempt under way.
    show(Progress::Checking, cx);
    // The attempt blocks for the download, so it runs off the main thread.
    cx.background_spawn(async move {
        updates.check_now();
    })
    .detach();
}

/// Makes the updater of one attempt, or says why this copy cannot update.
type MakeUpdater = Box<dyn Fn() -> Result<Box<dyn Updater>, String> + Send + Sync>;

/// The app's update attempts. Clone it to share it: the background loop and
/// a "Check for updates" control use the same one, so they never update at
/// the same time.
#[derive(Clone)]
pub struct Updates(Arc<Inner>);

impl Global for Updates {}

struct Inner {
    status: LiveStatus,
    /// Where the restart into an update is marked, so it starts in the tray.
    relaunch_marker: Option<PathBuf>,
    /// Told each step of an attempt as it is reached, from the attempt's
    /// thread.
    report: Box<dyn Fn(Progress) + Send + Sync>,
    /// Asks the app to quit. An installed update waits for the app to exit.
    quit: Box<dyn Fn() + Send + Sync>,
    updater: MakeUpdater,
    /// Held for the length of an attempt.
    attempt: Mutex<()>,
}

impl Updates {
    /// Updates done by Velopack. `report` is told each step of an attempt
    /// and `quit` asks the app to quit; both are called on the attempt's
    /// thread.
    pub fn new(
        status: LiveStatus,
        relaunch_marker: Option<PathBuf>,
        report: Box<dyn Fn(Progress) + Send + Sync>,
        quit: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self::with_updater(status, relaunch_marker, report, quit, || {
            Ok(Box::new(VelopackUpdater::new()?))
        })
    }

    /// As [`Updates::new`], with the updater each attempt uses.
    fn with_updater(
        status: LiveStatus,
        relaunch_marker: Option<PathBuf>,
        report: Box<dyn Fn(Progress) + Send + Sync>,
        quit: Box<dyn Fn() + Send + Sync>,
        updater: impl Fn() -> Result<Box<dyn Updater>, String> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Inner {
            status,
            relaunch_marker,
            report,
            quit,
            updater: Box::new(updater),
            attempt: Mutex::new(()),
        }))
    }

    /// Starts the background loop on its own thread, on the core's schedule.
    /// A copy that was not installed by the Setup has nothing to check.
    pub fn start_background(&self) {
        if let Err(reason) = (self.0.updater)() {
            log::info!("not checking for updates: {reason}");
            return;
        }
        let updates = self.clone();
        let spawned = thread::Builder::new().name("update".into()).spawn(move || {
            thread::sleep(FIRST_CHECK_DELAY);
            loop {
                let outcome = {
                    let _attempt = updates.0.attempt.lock().unwrap();
                    updates.attempt(true)
                };
                // After an install the app is quitting. Should it still be
                // here later, the updater gave up, and this tries again.
                thread::sleep(next_attempt_after(&outcome));
            }
        });
        if let Err(e) = spawned {
            log::warn!("could not start the update thread: {e}");
        }
    }

    /// Checks now and installs a newer version unless a game is running, for
    /// a "Check for updates" control. Blocks for the download, so call it
    /// off the main thread. The restart is not marked, so the updated app
    /// opens its window again.
    pub fn check_now(&self) -> Outcome {
        let Ok(_attempt) = self.0.attempt.try_lock() else {
            // The attempt under way reports its own steps; this one reports
            // nothing, so it does not replace them.
            return Outcome::Failed {
                reason: "an update is already being checked for; try again in a minute".into(),
            };
        };
        log::info!("checking for updates, as asked");
        let outcome = self.attempt(false);
        if matches!(outcome, Outcome::UpToDate) {
            log::info!("the app is up to date");
        }
        outcome
    }

    /// One attempt, under the core's rules, reporting each step.
    /// `in_background` marks the restart to start in the tray. An installed
    /// update is applied once the app has exited, so the app is asked to
    /// quit.
    fn attempt(&self, in_background: bool) -> Outcome {
        let report = &self.0.report;
        report(Progress::Checking);
        let outcome = match (self.0.updater)() {
            Ok(updater) => {
                let mut updater = Reporting {
                    updater,
                    found: None,
                    report,
                };
                let marker = self.0.relaunch_marker.as_deref().filter(|_| in_background);
                update::attempt(&mut updater, marker, || self.0.status.may_install())
            }
            Err(reason) => Outcome::Failed { reason },
        };
        match outcome.clone() {
            Outcome::UpToDate => report(Progress::UpToDate),
            Outcome::Deferred { version } => report(Progress::Waiting { version }),
            Outcome::Failed { reason } => report(Progress::Failed { reason }),
            // Reported as installing when the install started, and it still
            // is: the updater finishes once the app has quit.
            Outcome::Installed { .. } => (self.0.quit)(),
        }
        outcome
    }
}

/// An updater that reports the steps the core's attempt has no outcome for:
/// the download and the install starting.
struct Reporting<'a> {
    updater: Box<dyn Updater>,
    /// The version the check found.
    found: Option<String>,
    report: &'a (dyn Fn(Progress) + Send + Sync),
}

impl Updater for Reporting<'_> {
    fn check(&mut self) -> Result<Option<String>, String> {
        self.found = self.updater.check()?;
        Ok(self.found.clone())
    }

    fn download(&mut self) -> Result<(), String> {
        let version = self.found.clone().unwrap_or_default();
        (self.report)(Progress::Downloading { version });
        self.updater.download()
    }

    fn install(&mut self) -> Result<(), String> {
        let version = self.found.clone().unwrap_or_default();
        (self.report)(Progress::Installing { version });
        self.updater.install()
    }
}

/// The core's update operations, done by Velopack against GitHub Releases.
struct VelopackUpdater {
    manager: UpdateManager,
    found: Option<UpdateInfo>,
}

impl VelopackUpdater {
    /// Fails, with a reason for the user, in a copy the Setup did not
    /// install: Velopack finds no installation to update.
    fn new() -> Result<Self, String> {
        // The app's releases are published as pre-releases, which keeps them
        // away from the Tauri app's updater, so pre-releases are read.
        let source = GithubSource::new(RELEASES_REPOSITORY, None, true);
        let manager = UpdateManager::new(source, None, None).map_err(|e| {
            log::debug!("Velopack found no installation: {e}");
            "this copy was not installed by the Setup, so it does not update".to_string()
        })?;
        Ok(Self {
            manager,
            found: None,
        })
    }

    fn found(&self) -> Result<&UpdateInfo, String> {
        self.found
            .as_ref()
            .ok_or_else(|| "no update was found".to_string())
    }
}

impl Updater for VelopackUpdater {
    fn check(&mut self) -> Result<Option<String>, String> {
        match self
            .manager
            .check_for_updates()
            .map_err(|e| e.to_string())?
        {
            UpdateCheck::UpdateAvailable(found) => {
                let version = found.TargetFullRelease.Version.clone();
                self.found = Some(*found);
                Ok(Some(version))
            }
            UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => Ok(None),
        }
    }

    fn download(&mut self) -> Result<(), String> {
        self.manager
            .download_updates(self.found()?, None)
            .map_err(|e| e.to_string())
    }

    /// Starts Velopack's updater, which waits for the app to exit, replaces
    /// it and starts it again with the arguments this launch had.
    fn install(&mut self) -> Result<(), String> {
        let silent = true;
        let restart = true;
        self.manager
            .wait_exit_then_apply_updates(self.found()?, silent, restart, std::env::args().skip(1))
            .map_err(|e| e.to_string())
    }
}

/// A fake updater for tests of the update controls.
#[cfg(test)]
pub mod testing {
    use recorder_core::update::Updater;

    use super::{LiveStatus, Progress, Updates};

    /// An updater that finds `available` and installs it without doing
    /// anything.
    #[derive(Clone)]
    pub struct FakeRelease {
        pub available: Option<&'static str>,
        pub download_fails: bool,
    }

    impl FakeRelease {
        /// Version 0.2.0 is ready.
        pub fn newer() -> Self {
            Self {
                available: Some("0.2.0"),
                download_fails: false,
            }
        }

        /// The app is up to date.
        pub fn none() -> Self {
            Self {
                available: None,
                download_fails: false,
            }
        }
    }

    impl Updater for FakeRelease {
        fn check(&mut self) -> Result<Option<String>, String> {
            Ok(self.available.map(str::to_string))
        }

        fn download(&mut self) -> Result<(), String> {
            if self.download_fails {
                return Err("the download broke (test)".into());
            }
            Ok(())
        }

        fn install(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    /// The updates of an app whose updater finds `release`.
    pub fn updates(
        release: FakeRelease,
        status: LiveStatus,
        report: impl Fn(Progress) + Send + Sync + 'static,
        quit: impl Fn() + Send + Sync + 'static,
    ) -> Updates {
        Updates::with_updater(status, None, Box::new(report), Box::new(quit), move || {
            Ok(Box::new(release.clone()))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::SystemTime;

    use gpui_kit::TestAppContext;
    use recorder_core::game::DEADLOCK;
    use recorder_core::report::ReportSource;
    use recorder_core::session::Phase;
    use recorder_core::update::take_relaunch_mark;

    use super::testing::FakeRelease;
    use super::*;
    use crate::app::{self, AppEvent};
    use crate::pages::activity::Report;
    use crate::settings::SettingsStore;

    fn recording() -> Status {
        Status::new(
            &DEADLOCK.name,
            Phase::Recording,
            Some("81038409".into()),
            false,
        )
    }

    fn version() -> String {
        "0.2.0".into()
    }

    /// The updates of an app, with what they reported and how often they
    /// asked the app to quit.
    struct Fixture {
        updates: Updates,
        reported: Arc<Mutex<Vec<Progress>>>,
        quits: Arc<AtomicUsize>,
    }

    impl Fixture {
        /// An app whose updater finds `release`.
        fn new(release: FakeRelease, status: LiveStatus, marker: Option<PathBuf>) -> Self {
            Self::build(|report, quit| {
                Updates::with_updater(status, marker, report, quit, move || {
                    Ok(Box::new(release.clone()))
                })
            })
        }

        /// An app that finds version 0.2.0 and is not playing.
        fn newer_release() -> Self {
            Self::new(FakeRelease::newer(), LiveStatus::default(), None)
        }

        fn build(
            updates: impl FnOnce(
                Box<dyn Fn(Progress) + Send + Sync>,
                Box<dyn Fn() + Send + Sync>,
            ) -> Updates,
        ) -> Self {
            let reported = Arc::new(Mutex::new(Vec::new()));
            let quits = Arc::new(AtomicUsize::new(0));
            let (to_report, counted) = (reported.clone(), quits.clone());
            let updates = updates(
                Box::new(move |progress| to_report.lock().unwrap().push(progress)),
                Box::new(move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                }),
            );
            Self {
                updates,
                reported,
                quits,
            }
        }

        fn reported(&self) -> Vec<Progress> {
            self.reported.lock().unwrap().clone()
        }

        fn quits(&self) -> usize {
            self.quits.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn a_copy_the_setup_did_not_install_does_not_update() {
        let app =
            Fixture::build(|report, quit| Updates::new(LiveStatus::default(), None, report, quit));

        let Outcome::Failed { reason } = app.updates.check_now() else {
            panic!("a test binary is not an installed app");
        };

        assert_eq!(
            reason,
            "this copy was not installed by the Setup, so it does not update"
        );
        assert_eq!(
            app.reported(),
            [Progress::Checking, Progress::Failed { reason }]
        );
        assert_eq!(app.quits(), 0);
    }

    #[test]
    fn a_check_reports_each_step_and_asks_the_app_to_quit_into_the_update() {
        let app = Fixture::newer_release();

        let outcome = app.updates.check_now();

        assert_eq!(outcome, Outcome::Installed { version: version() });
        assert_eq!(
            app.reported(),
            [
                Progress::Checking,
                Progress::Downloading { version: version() },
                Progress::Installing { version: version() },
            ]
        );
        assert_eq!(app.quits(), 1);
    }

    #[test]
    fn a_check_with_no_newer_release_reports_up_to_date() {
        let app = Fixture::new(FakeRelease::none(), LiveStatus::default(), None);

        app.updates.check_now();

        assert_eq!(app.reported(), [Progress::Checking, Progress::UpToDate]);
        assert_eq!(app.quits(), 0);
    }

    #[test]
    fn a_failed_download_is_reported_with_its_reason() {
        let release = FakeRelease {
            download_fails: true,
            ..FakeRelease::newer()
        };
        let app = Fixture::new(release, LiveStatus::default(), None);

        app.updates.check_now();

        assert_eq!(
            app.reported(),
            [
                Progress::Checking,
                Progress::Downloading { version: version() },
                Progress::Failed {
                    reason: "could not download version 0.2.0: the download broke (test)".into()
                },
            ]
        );
        assert_eq!(app.quits(), 0);
    }

    #[test]
    fn an_update_waits_while_a_match_is_recorded() {
        let status = LiveStatus::default();
        status.set(&recording());
        let app = Fixture::new(FakeRelease::newer(), status.clone(), None);

        let outcome = app.updates.check_now();

        assert_eq!(outcome, Outcome::Deferred { version: version() });
        assert_eq!(
            app.reported(),
            [Progress::Checking, Progress::Waiting { version: version() }]
        );
        assert_eq!(app.quits(), 0, "the app must keep running");

        status.set(&Status::idle());
        assert!(matches!(
            app.updates.attempt(true),
            Outcome::Installed { .. }
        ));
    }

    #[test]
    fn an_update_waits_while_a_test_recording_runs() {
        let status = LiveStatus::default();
        status.set(&Status::new(&DEADLOCK.name, Phase::Idle, None, true));
        let app = Fixture::new(FakeRelease::newer(), status, None);

        app.updates.check_now();

        assert_eq!(
            app.reported(),
            [Progress::Checking, Progress::Waiting { version: version() }]
        );
        assert_eq!(app.quits(), 0);
    }

    #[test]
    fn a_background_update_reports_its_steps_too() {
        let app = Fixture::newer_release();

        app.updates.attempt(true);

        assert_eq!(
            app.reported(),
            [
                Progress::Checking,
                Progress::Downloading { version: version() },
                Progress::Installing { version: version() },
            ]
        );
    }

    #[test]
    fn only_a_background_update_restarts_into_the_tray() {
        let folder = tempfile::tempdir().unwrap();
        let marker = folder.path().join("relaunched-after-update");
        let app = Fixture::new(
            FakeRelease::newer(),
            LiveStatus::default(),
            Some(marker.clone()),
        );

        app.updates.check_now();
        assert!(
            !take_relaunch_mark(&marker, SystemTime::now()),
            "an update the player asked for opens the window again"
        );

        app.updates.attempt(true);
        assert!(take_relaunch_mark(&marker, SystemTime::now()));
    }

    #[gpui_kit::test]
    fn the_update_rule_follows_the_status_the_engine_sends(cx: &mut TestAppContext) {
        let status = LiveStatus::default();
        let (events, received) = async_channel::unbounded();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(status.clone());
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
            let settings = SettingsStore::detached(Default::default());
            let library = crate::library::LibraryFiles::in_memory();
            app::start(
                Status::idle(),
                received,
                None,
                settings,
                library,
                report,
                true,
                cx,
            );
        });
        assert!(status.may_install());

        events.send_blocking(AppEvent::Status(recording())).unwrap();
        cx.run_until_parked();
        assert!(!status.may_install());

        events
            .send_blocking(AppEvent::Status(Status::idle()))
            .unwrap();
        cx.run_until_parked();
        assert!(status.may_install());
    }
}
