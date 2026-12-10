//! The app updating itself: checks GitHub Releases in the background, or
//! when asked, and installs a newer version while no game runs.
//!
//! When and in what order is `recorder_core::update`: this module supplies
//! the operations with Velopack ([`VelopackUpdater`]) and the two things the
//! core's rules need from the app, the live status ([`LiveStatus`]) and a way
//! to quit. Only a copy installed by the Setup updates; a development build
//! or a bare exe is told it cannot. What is relied on from Velopack is in
//! `docs/apis/velopack.md`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use async_channel::Sender;
use gpui_kit::{App, Global};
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
    let updates = Updates::new(status.clone(), relaunch_marker, move || {
        // As the tray's Quit: the engine ends what it is doing first. If
        // its thread is gone nothing can be recording.
        if engine.send(EngineRequest::Quit).is_err() {
            let _ = events.send_blocking(AppEvent::Quit);
        }
    });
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
    /// Asks the app to quit. An installed update waits for the app to exit.
    quit: Box<dyn Fn() + Send + Sync>,
    /// Held for the length of an attempt.
    attempt: Mutex<()>,
}

impl Updates {
    pub fn new(
        status: LiveStatus,
        relaunch_marker: Option<PathBuf>,
        quit: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Inner {
            status,
            relaunch_marker,
            quit: Box::new(quit),
            attempt: Mutex::new(()),
        }))
    }

    /// Starts the background loop on its own thread, on the core's schedule.
    /// A copy that was not installed by the Setup has nothing to check.
    pub fn start_background(&self) {
        if let Err(reason) = VelopackUpdater::new() {
            log::info!("not checking for updates: {reason}");
            return;
        }
        let updates = self.clone();
        let spawned = thread::Builder::new().name("update".into()).spawn(move || {
            thread::sleep(FIRST_CHECK_DELAY);
            loop {
                let outcome = {
                    let _attempt = updates.0.attempt.lock().unwrap();
                    updates.attempt(VelopackUpdater::new(), true)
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
    #[allow(dead_code)] // The update controls (#31) call this.
    pub fn check_now(&self) -> Outcome {
        let Ok(_attempt) = self.0.attempt.try_lock() else {
            return Outcome::Failed {
                reason: "an update is already being checked for; try again in a minute".into(),
            };
        };
        log::info!("checking for updates, as asked");
        let outcome = self.attempt(VelopackUpdater::new(), false);
        if matches!(outcome, Outcome::UpToDate) {
            log::info!("the app is up to date");
        }
        outcome
    }

    /// One attempt with `updater`, under the core's rules. `in_background`
    /// marks the restart to start in the tray. An installed update is
    /// applied once the app has exited, so the app is asked to quit.
    fn attempt(&self, updater: Result<impl Updater, String>, in_background: bool) -> Outcome {
        let mut updater = match updater {
            Ok(updater) => updater,
            Err(reason) => return Outcome::Failed { reason },
        };
        let marker = self.0.relaunch_marker.as_deref().filter(|_| in_background);
        let outcome = update::attempt(&mut updater, marker, || self.0.status.may_install());
        if matches!(outcome, Outcome::Installed { .. }) {
            (self.0.quit)();
        }
        outcome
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::SystemTime;

    use gpui_kit::TestAppContext;
    use recorder_core::game::DEADLOCK;
    use recorder_core::report::ReportSource;
    use recorder_core::session::Phase;
    use recorder_core::update::take_relaunch_mark;

    use super::*;
    use crate::app::{self, AppEvent};
    use crate::pages::activity::Report;
    use crate::settings::SettingsStore;

    /// An updater that always has version 0.2.0 ready.
    struct NewerRelease;

    impl Updater for NewerRelease {
        fn check(&mut self) -> Result<Option<String>, String> {
            Ok(Some("0.2.0".into()))
        }

        fn download(&mut self) -> Result<(), String> {
            Ok(())
        }

        fn install(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    fn recording() -> Status {
        Status::new(
            &DEADLOCK.name,
            Phase::Recording,
            Some("81038409".into()),
            false,
        )
    }

    /// The updates of an app, and how often it was asked to quit.
    fn updates(status: LiveStatus, marker: Option<PathBuf>) -> (Updates, Arc<AtomicUsize>) {
        let quits = Arc::new(AtomicUsize::new(0));
        let counted = quits.clone();
        let updates = Updates::new(status, marker, move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        (updates, quits)
    }

    #[test]
    fn a_copy_the_setup_did_not_install_does_not_update() {
        let (updates, quits) = updates(LiveStatus::default(), None);

        let Outcome::Failed { reason } = updates.check_now() else {
            panic!("a test binary is not an installed app");
        };

        assert_eq!(
            reason,
            "this copy was not installed by the Setup, so it does not update"
        );
        assert_eq!(quits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_installed_update_asks_the_app_to_quit() {
        let (updates, quits) = updates(LiveStatus::default(), None);

        let outcome = updates.attempt(Ok(NewerRelease), false);

        assert_eq!(
            outcome,
            Outcome::Installed {
                version: "0.2.0".into()
            }
        );
        assert_eq!(quits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_update_waits_while_a_match_is_recorded() {
        let status = LiveStatus::default();
        status.set(&recording());
        let (updates, quits) = updates(status.clone(), None);

        let outcome = updates.attempt(Ok(NewerRelease), true);

        assert_eq!(
            outcome,
            Outcome::Deferred {
                version: "0.2.0".into()
            }
        );
        assert_eq!(quits.load(Ordering::SeqCst), 0, "the app must keep running");

        status.set(&Status::idle());
        assert!(matches!(
            updates.attempt(Ok(NewerRelease), true),
            Outcome::Installed { .. }
        ));
    }

    #[test]
    fn only_a_background_update_restarts_into_the_tray() {
        let folder = tempfile::tempdir().unwrap();
        let marker = folder.path().join("relaunched-after-update");
        let (updates, _) = updates(LiveStatus::default(), Some(marker.clone()));

        updates.attempt(Ok(NewerRelease), false);
        assert!(
            !take_relaunch_mark(&marker, SystemTime::now()),
            "an update the player asked for opens the window again"
        );

        updates.attempt(Ok(NewerRelease), true);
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
            app::start(Status::idle(), received, None, settings, report, true, cx);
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
