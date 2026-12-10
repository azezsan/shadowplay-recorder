//! The recorder interface: what the engine and the match session ask of
//! whatever makes the video file, and the one place a finished recording is
//! named.
//!
//! The interface says nothing about how a recorder works. How a recording is
//! started, how it is known to have started and where its file comes from
//! are each recorder's own business; `shadowplay` holds the only recorder
//! today. Which recorder runs is chosen by the app that builds the engine
//! (`Engine::new`), never by a setting.
//!
//! One recording is in progress at a time: the session names the game with
//! `follow`, calls `start`, polls
//! `start_state` on every tick until it leaves [`StartState::Starting`],
//! and later calls `stop` and then `finished_file`. The session names the
//! file with [`name_recording`].

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::game::GameIdentity;
use crate::settings::Settings;
use crate::test_recording::TestRecordingError;

pub(crate) const RECORDING_EXTENSIONS: [&str; 3] = ["mp4", "mkv", "mov"];

/// What a recorder can do besides record. The app offers only what its
/// recorder has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// A recording can be paused and resumed.
    pub pause: bool,
    /// The last minutes of play can be saved without a recording running.
    pub instant_replay: bool,
    /// A still picture of the game can be saved.
    pub screenshots: bool,
}

/// A check of the setup checklist that only some recorders need. A recorder
/// lists the ones it needs; the checklist runs and explains them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderCheck {
    /// The NVIDIA overlay is reachable through its debug port.
    Overlay,
}

/// How far a recording asked for with [`Recorder::start`] has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartState {
    /// Asked for; the recorder is still working on it.
    Starting,
    /// The recording is running.
    Started,
    /// The recorder gave up, or nothing was asked for. Nothing is recording
    /// as far as the recorder knows.
    Failed,
}

/// What the engine and the match session need from a recorder.
pub trait Recorder {
    fn capabilities(&self) -> Capabilities;

    /// The setup checks this recorder needs before it can record.
    fn setup_checks(&self) -> &'static [RecorderCheck];

    /// Takes changed settings into use. Called with the first settings and
    /// then whenever they change.
    fn apply_settings(&mut self, _settings: &Settings) {}

    /// The game recordings are of from now on. Called before the game's
    /// first recording, and only while nothing is recording.
    fn follow(&mut self, game: &GameIdentity);

    /// The folder recordings are saved to from now on. Only called while
    /// nothing is recording.
    fn set_recordings_folder(&mut self, folder: &Path);

    /// Asks for a recording to start. Does not block and does not report
    /// success: [`Recorder::start_state`] does. `since` is the wall-clock
    /// time the match began, the earliest the recording could have begun;
    /// `now` is the monotonic time `start_state` is later called with.
    fn start(&mut self, since: SystemTime, now: Duration);

    /// Whether the recording asked for has started. Polled on every tick
    /// while it is [`StartState::Starting`], so a recorder may do here
    /// whatever starting takes over time.
    fn start_state(&mut self, now: Duration) -> StartState;

    /// Stops the recording and saves it. Also called when the start never
    /// succeeded or is still in progress, which ends the start; a recorder
    /// must then stop only what really is recording. Returns whether there
    /// was a recording to stop.
    fn stop(&mut self) -> bool;

    /// Where the recording just stopped was saved, once the file is complete
    /// and safe to rename. May block while the recorder finishes writing.
    /// `None` if no file came of it.
    fn finished_file(&mut self) -> Option<PathBuf>;

    /// Records a few seconds to prove the recorder works, for the setup
    /// checklist, and returns the file it recorded. Blocks for the test's
    /// length. Only called while nothing is recording.
    fn test_recording(&mut self) -> Result<PathBuf, TestRecordingError>;
}

/// Names a finished recording after its match id, keeping its extension and
/// folder. Returns the new path, or `None` if the file keeps its old name.
pub fn name_recording(recording: &Path, match_id: &str) -> Option<PathBuf> {
    let name = sanitize(match_id);
    if name.is_empty() {
        log::warn!("match id {match_id:?} gives an empty file name; leaving the file as is");
        return None;
    }
    let target = match recording.extension() {
        Some(ext) => recording.with_file_name(format!("{name}.{}", ext.to_string_lossy())),
        None => recording.with_file_name(name),
    };
    if target == recording {
        return Some(target);
    }
    match fs::rename(recording, &target) {
        Ok(()) => Some(target),
        Err(e) => {
            log::warn!("could not rename {recording:?}: {e}");
            None
        }
    }
}

pub(crate) fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.contains(&e.to_lowercase().as_str()))
}

/// Keeps letters, digits, space, `_`, `-` and `.`; everything else becomes `_`.
fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " _-.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
pub(crate) mod testing {
    use std::fs::File;

    use super::*;

    /// What a [`FakeRecorder`] was asked to do that a real one would act on.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Call {
        Start,
        Stop,
    }

    /// A recorder for the engine and session tests. A recording it starts is
    /// a real file in its recordings folder, so naming and the retention
    /// rules work on it.
    pub struct FakeRecorder {
        /// The starts asked for and the stops that had something to stop.
        pub calls: Vec<Call>,
        /// False for a recorder whose recordings never start.
        pub starts: bool,
        /// What a test recording fails with; `None` lets it pass.
        pub test_failure: Option<TestRecordingError>,
        pub capabilities: Capabilities,
        pub checks: &'static [RecorderCheck],
        /// The name of the game last followed.
        pub following: Option<String>,
        folder: PathBuf,
        state: StartState,
        in_progress: Option<PathBuf>,
        finished: Option<PathBuf>,
    }

    impl FakeRecorder {
        /// The file a recording is written to until it is named.
        pub const IN_PROGRESS: &str = "in-progress.mp4";

        pub fn new() -> Self {
            Self {
                calls: Vec::new(),
                starts: true,
                test_failure: None,
                capabilities: Capabilities::default(),
                checks: &[],
                following: None,
                folder: PathBuf::new(),
                state: StartState::Failed,
                in_progress: None,
                finished: None,
            }
        }

        pub fn stops(&self) -> usize {
            self.calls.iter().filter(|c| **c == Call::Stop).count()
        }

        /// Writes the recording's file, last modified a little in the
        /// future as a file still being written would be.
        fn write_recording(&mut self) {
            let path = self.folder.join(Self::IN_PROGRESS);
            fs::write(&path, vec![b'x'; 1024]).unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() + Duration::from_secs(5))
                .unwrap();
            self.in_progress = Some(path);
        }
    }

    impl Recorder for FakeRecorder {
        fn capabilities(&self) -> Capabilities {
            self.capabilities
        }

        fn setup_checks(&self) -> &'static [RecorderCheck] {
            self.checks
        }

        fn follow(&mut self, game: &GameIdentity) {
            self.following = Some(game.name.to_string());
        }

        fn set_recordings_folder(&mut self, folder: &Path) {
            self.folder = folder.to_path_buf();
        }

        fn start(&mut self, _since: SystemTime, _now: Duration) {
            self.calls.push(Call::Start);
            self.state = StartState::Starting;
        }

        /// A recording takes one poll to start: the first poll after `start`
        /// still reports it starting.
        fn start_state(&mut self, _now: Duration) -> StartState {
            if self.state == StartState::Starting {
                if !self.starts {
                    self.state = StartState::Failed;
                } else if self.in_progress.is_none() {
                    self.write_recording();
                } else {
                    self.state = StartState::Started;
                }
            }
            self.state
        }

        fn stop(&mut self) -> bool {
            self.state = StartState::Failed;
            self.finished = self.in_progress.take();
            if self.finished.is_some() {
                self.calls.push(Call::Stop);
            }
            self.finished.is_some()
        }

        fn finished_file(&mut self) -> Option<PathBuf> {
            self.finished.take()
        }

        fn test_recording(&mut self) -> Result<PathBuf, TestRecordingError> {
            if let Some(failure) = self.test_failure.clone() {
                return Err(failure);
            }
            self.calls.push(Call::Start);
            self.write_recording();
            self.calls.push(Call::Stop);
            Ok(self.in_progress.take().unwrap())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_recording_after_its_match_id() {
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("Deadlock 2026.11.18.mp4");
        fs::write(&recording, b"x").unwrap();

        let named = name_recording(&recording, "81038409").unwrap();
        assert_eq!(named, dir.path().join("81038409.mp4"));
        assert!(named.exists());
        assert!(!recording.exists());
    }

    #[test]
    fn a_match_id_with_unsafe_characters_still_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("raw.mkv");
        fs::write(&recording, b"x").unwrap();

        let named = name_recording(&recording, " a/b:c ").unwrap();
        assert_eq!(named, dir.path().join("a_b_c.mkv"));
    }

    #[test]
    fn a_recording_keeps_its_name_when_the_match_id_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("raw.mp4");
        fs::write(&recording, b"x").unwrap();

        assert_eq!(name_recording(&recording, "  "), None);
        assert!(recording.exists());
    }
}
