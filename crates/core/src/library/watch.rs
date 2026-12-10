//! Says when the recordings folder has changed and gone quiet again.
//!
//! A save or a copy changes a folder many times over. [`watch`] waits
//! until nothing has changed for a while and then reports once, so the
//! library rescans once per burst.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use notify::{EventKind, RecursiveMode, Watcher as _};

/// How long the folder must be quiet before a change is reported.
pub const QUIET: Duration = Duration::from_millis(500);

/// Watches for as long as it is held. Dropping it ends the watch.
pub struct Watcher {
    _watching: notify::RecommendedWatcher,
}

/// Calls `changed`, on a thread of its own, each time something under
/// `folder` changed and then nothing did for `quiet`.
///
/// Fails when the folder cannot be watched, as some network folders
/// cannot. The library then refreshes only when its page is shown.
pub fn watch(
    folder: &Path,
    quiet: Duration,
    changed: impl Fn() + Send + 'static,
) -> Result<Watcher, String> {
    let (changes, heard) = mpsc::channel();
    let mut watching = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // Reading a file is not a change. An error may hide one.
        if !matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
            let _ = changes.send(());
        }
    })
    .map_err(|e| e.to_string())?;
    watching
        .watch(folder, RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;
    thread::Builder::new()
        .name("library-watch".into())
        .spawn(move || {
            // Each pass waits for a first change, then for the quiet after
            // the last. The channel closes when the watcher is dropped.
            while heard.recv().is_ok() {
                loop {
                    match heard.recv_timeout(quiet) {
                        Ok(()) => {}
                        Err(RecvTimeoutError::Timeout) => break changed(),
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Watcher {
        _watching: watching,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::Receiver;
    use std::time::Instant;

    use tempfile::TempDir;

    use super::*;

    /// A watched folder and the times its changes were reported at.
    struct Fixture {
        folder: TempDir,
        reports: Receiver<Instant>,
        _watcher: Watcher,
    }

    /// Long enough for the system to deliver a change and the quiet to pass.
    const PATIENCE: Duration = Duration::from_secs(10);

    impl Fixture {
        fn new() -> Self {
            let folder = TempDir::new().unwrap();
            fs::create_dir(folder.path().join("Deadlock")).unwrap();
            let (report, reports) = mpsc::channel();
            let watcher = watch(folder.path(), QUIET, move || {
                let _ = report.send(Instant::now());
            })
            .unwrap();
            // Changes from before the watch began are not the test's.
            thread::sleep(Duration::from_millis(200));
            while reports.recv_timeout(2 * QUIET).is_ok() {}
            Self {
                folder,
                reports,
                _watcher: watcher,
            }
        }

        fn write(&self, path: &str) -> Instant {
            fs::write(self.folder.path().join(path), b"video").unwrap();
            Instant::now()
        }
    }

    #[test]
    fn a_change_is_reported_once_the_folder_has_been_quiet_for_half_a_second() {
        let f = Fixture::new();

        let written = f.write("Deadlock/a.mp4");

        let reported = f.reports.recv_timeout(PATIENCE).unwrap();
        assert!(reported - written >= QUIET, "{:?}", reported - written);
    }

    #[test]
    fn a_burst_of_changes_is_reported_once_after_the_last() {
        let f = Fixture::new();

        let mut last = Instant::now();
        for file in ["a.mp4", "b.mp4", "c.mp4", "d.mp4"] {
            last = f.write(file);
            thread::sleep(QUIET / 3);
        }

        let reported = f.reports.recv_timeout(PATIENCE).unwrap();
        assert!(reported - last >= QUIET / 2, "{:?}", reported - last);
        assert!(
            f.reports.recv_timeout(2 * QUIET).is_err(),
            "one burst is one report"
        );
    }

    #[test]
    fn a_removed_file_and_a_later_change_are_each_reported() {
        let f = Fixture::new();
        f.write("Deadlock/a.mp4");
        f.reports.recv_timeout(PATIENCE).unwrap();

        fs::remove_file(f.folder.path().join("Deadlock/a.mp4")).unwrap();

        f.reports.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn a_folder_that_is_not_there_cannot_be_watched() {
        let folder = TempDir::new().unwrap();

        assert!(watch(&folder.path().join("gone"), QUIET, || {}).is_err());
    }
}
