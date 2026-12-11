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
//! `follow`, calls `start`, polls `start_state` on every tick while the
//! recording starts and while it runs, and later calls `stop` and then
//! `finished_file`. A recording that stops answering [`StartState::Started`]
//! ended by itself; the session then saves what there is of it. The session
//! names the file: with `recording_name::file` for a recorder whose
//! recordings go in a folder per game ([`Capabilities::game_folders`]), and
//! with [`name_recording`] for ShadowPlay.
//!
//! The engine also calls `tick` on every step, in a match or not, for a
//! recorder that has something to keep going between recordings.
//!
//! A screenshot is asked for with `take_screenshot` at any time, recording
//! or not, and what came of it is collected with `shots` on every step. The
//! engine names the file with [`screenshot_file`] and allows one at a time.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::game::GameIdentity;
use crate::platform::LocalTime;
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
    /// A game without a detector can be recorded, one recording per play
    /// session. ShadowPlay cannot: it is set up for Deadlock's matches.
    pub play_sessions: bool,

    // The recordings folder as the library's root (#38).
    /// A recording can be saved in any folder, so the recordings folder
    /// holds one folder per game and a recording is named with its game and
    /// its start (`recording_name`). ShadowPlay cannot: it saves each game's
    /// recordings in the one folder it is set to, which today's app takes
    /// as its recordings folder.
    pub game_folders: bool,
}

/// A check of the setup checklist that only some recorders need. A recorder
/// lists the ones it needs; the checklist runs and explains them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderCheck {
    /// The NVIDIA overlay is reachable through its debug port.
    Overlay,
    /// The built-in recorder is ready: its process runs OBS's engine and
    /// the engine found a video encoder.
    BuiltIn,
}

/// How far a recording asked for with [`Recorder::start`] has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartState {
    /// Asked for; the recorder is still working on it.
    Starting,
    /// The recording is running.
    Started,
    /// The recorder gave up, the recording ended by itself, or nothing was
    /// asked for. Nothing is recording as far as the recorder knows.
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
    /// whatever starting takes over time. Polled on every tick while the
    /// recording runs too: [`StartState::Failed`] then says it ended by
    /// itself, and `stop` and `finished_file` are called for what was
    /// recorded.
    fn start_state(&mut self, now: Duration) -> StartState;

    /// Called on every step of the engine, recording or not, before
    /// anything else is asked. For what a recorder keeps going by itself.
    fn tick(&mut self, _now: Duration) {}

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

    /// Pauses the recording in progress, or lets it go on, in the same
    /// file. Returns whether the recorder took it; one that cannot pause
    /// (see `capabilities`) never does.
    fn set_paused(&mut self, _paused: bool) -> bool {
        false
    }

    /// Whether the recording in progress is paused.
    fn is_paused(&self) -> bool {
        false
    }

    // Screenshots (#83).
    /// Asks for a still of the picture as it is now, as a PNG in `file`,
    /// which does not exist yet. Does not block: what came of it is told by
    /// [`Recorder::shots`]. It works while nothing records, and never
    /// changes what is captured. An error says why it was not even asked.
    fn take_screenshot(&mut self, _file: &Path) -> Result<(), String> {
        Err("this recorder takes no screenshots".into())
    }

    /// What came of the screenshots asked for, since the last call. Called
    /// on every step.
    fn shots(&mut self) -> Vec<Shot> {
        Vec::new()
    }
}

/// What came of a screenshot asked for with [`Recorder::take_screenshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shot {
    /// The picture is in `file`, whole.
    Taken {
        file: PathBuf,
        /// The app's own sounds are being recorded just now, so no shutter
        /// sound should play.
        silent: bool,
    },
    /// Nothing is at `file`; `reason` is a sentence for the activity.
    Failed { file: PathBuf, reason: String },
}

/// How many recordings of one match are told apart by a number.
const MOST_PARTS: u32 = 99;

/// Names a finished recording after its match id, keeping its extension and
/// folder. This is the name today's app gives, in the one folder ShadowPlay
/// saves in. A match recorded before keeps that recording: this one gets a
/// number after the id, as in `81038409 (2).mp4`. Returns the new path, or
/// `None` if the file keeps its old name.
pub fn name_recording(recording: &Path, match_id: &str) -> Option<PathBuf> {
    let name = sanitize(match_id);
    if name.is_empty() {
        log::warn!("match id {match_id:?} gives an empty file name; leaving the file as is");
        return None;
    }
    rename_to_free(recording, &name)
}

/// Names a recording started by hand after what it shows and when it began,
/// as in `Deadlock 2026-12-10 14.03.22.mp4`. `game` is the game running at
/// the time; with none the name starts with `Recording`. Returns the new
/// path, or `None` if the file keeps its old name.
pub fn name_recording_by_hand(
    recording: &Path,
    game: Option<&str>,
    began: LocalTime,
) -> Option<PathBuf> {
    let subject = game.map(sanitize).filter(|game| !game.is_empty());
    let subject = subject.unwrap_or_else(|| "Recording".into());
    rename_to_free(recording, &format!("{subject} {}", began.for_file_name()))
}

/// Where a screenshot taken at `taken` goes: in `folder`, named as a
/// recording started by hand is, after the game running at the time (or
/// `Screenshot` with none) and the time, as in
/// `Deadlock 2026-12-10 14.03.22.png`. A name that is taken gets a number.
/// `None` when 99 are.
pub fn screenshot_file(folder: &Path, game: Option<&str>, taken: LocalTime) -> Option<PathBuf> {
    let subject = game.map(sanitize).filter(|game| !game.is_empty());
    let subject = subject.unwrap_or_else(|| "Screenshot".into());
    let name = format!("{subject} {}", taken.for_file_name());
    std::iter::once(format!("{name}.{SCREENSHOT_EXTENSION}"))
        .chain((2..=MOST_PARTS).map(|part| format!("{name} ({part}).{SCREENSHOT_EXTENSION}")))
        .map(|name| folder.join(name))
        .find(|file| !file.exists())
}

/// A screenshot is a PNG.
pub const SCREENSHOT_EXTENSION: &str = "png";

/// Renames `recording` to `name`, keeping its extension and folder, with a
/// number after the name if a file has it already.
fn rename_to_free(recording: &Path, name: &str) -> Option<PathBuf> {
    let (name, match_id) = (name.to_string(), name);
    let named = |name: String| match recording.extension() {
        Some(ext) => recording.with_file_name(format!("{name}.{}", ext.to_string_lossy())),
        None => recording.with_file_name(name),
    };
    let target = named(name.clone());
    if target == recording {
        return Some(target);
    }
    let target = match target.exists() {
        false => target,
        true => {
            let free = (2..=MOST_PARTS)
                .map(|part| named(format!("{name} ({part})")))
                .find(|target| !target.exists());
            let Some(free) = free else {
                log::warn!("{match_id} has {MOST_PARTS} recordings; leaving {recording:?}");
                return None;
            };
            free
        }
    };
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
        Pause,
        Resume,
    }

    /// A recorder for the engine and session tests. A recording it starts is
    /// a real file in its recordings folder, so naming and the retention
    /// rules work on it.
    pub struct FakeRecorder {
        /// The starts asked for and the stops that had something to stop.
        pub calls: Vec<Call>,
        /// False for a recorder whose recordings never start.
        pub starts: bool,
        /// How many more polls a start takes, as when a recorder tries
        /// again inside its start window.
        pub slow_start: u32,
        /// What a test recording fails with; `None` lets it pass.
        pub test_failure: Option<TestRecordingError>,
        pub capabilities: Capabilities,
        pub checks: &'static [RecorderCheck],
        /// The name of the game last followed.
        pub following: Option<String>,
        /// How often `tick` was called.
        pub ticks: u32,
        pub paused: bool,
        /// The files screenshots were asked into.
        pub screenshots_asked: Vec<PathBuf>,
        /// False for a recorder that says nothing of a screenshot until
        /// `answer_screenshot`.
        pub answers_screenshots: bool,
        /// Why screenshots fail; `None` takes them.
        pub screenshot_failure: Option<String>,
        /// Whether a screenshot is told as one to play no sound for.
        pub silent_screenshots: bool,
        shots: Vec<Shot>,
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
                slow_start: 0,
                test_failure: None,
                capabilities: Capabilities::default(),
                checks: &[],
                following: None,
                ticks: 0,
                paused: false,
                screenshots_asked: Vec::new(),
                answers_screenshots: true,
                screenshot_failure: None,
                silent_screenshots: false,
                shots: Vec::new(),
                folder: PathBuf::new(),
                state: StartState::Failed,
                in_progress: None,
                finished: None,
            }
        }

        /// Ends the recording as a recorder would by itself: what was
        /// recorded stays, to be asked for with `stop`.
        pub fn end_recording(&mut self) {
            self.state = StartState::Failed;
        }

        /// Answers the screenshot asked for last, as a recorder does that
        /// took its time.
        pub fn answer_screenshot(&mut self) {
            let file = self.screenshots_asked.last().unwrap().clone();
            self.shots.push(match self.screenshot_failure.clone() {
                Some(reason) => Shot::Failed { file, reason },
                None => {
                    fs::write(&file, b"a picture").unwrap();
                    Shot::Taken {
                        file,
                        silent: self.silent_screenshots,
                    }
                }
            });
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
                } else if self.slow_start > 0 {
                    self.slow_start -= 1;
                } else if self.in_progress.is_none() {
                    self.write_recording();
                } else {
                    self.state = StartState::Started;
                }
            }
            self.state
        }

        fn tick(&mut self, _now: Duration) {
            self.ticks += 1;
        }

        fn set_paused(&mut self, paused: bool) -> bool {
            if !self.capabilities.pause || self.state != StartState::Started {
                return false;
            }
            self.paused = paused;
            self.calls
                .push(if paused { Call::Pause } else { Call::Resume });
            true
        }

        fn is_paused(&self) -> bool {
            self.paused
        }

        fn stop(&mut self) -> bool {
            self.state = StartState::Failed;
            self.paused = false;
            self.finished = self.in_progress.take();
            if self.finished.is_some() {
                self.calls.push(Call::Stop);
            }
            self.finished.is_some()
        }

        fn finished_file(&mut self) -> Option<PathBuf> {
            self.finished.take()
        }

        fn take_screenshot(&mut self, file: &Path) -> Result<(), String> {
            if !self.capabilities.screenshots {
                return Err("this recorder takes no screenshots".into());
            }
            self.screenshots_asked.push(file.to_path_buf());
            if self.answers_screenshots {
                self.answer_screenshot();
            }
            Ok(())
        }

        fn shots(&mut self) -> Vec<Shot> {
            std::mem::take(&mut self.shots)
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
    fn a_second_recording_of_a_match_does_not_replace_the_first() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("81038409.mp4"), b"first").unwrap();
        for (raw, expected) in [("b.mp4", "81038409 (2).mp4"), ("c.mp4", "81038409 (3).mp4")] {
            let recording = dir.path().join(raw);
            fs::write(&recording, b"later").unwrap();

            let named = name_recording(&recording, "81038409").unwrap();

            assert_eq!(named, dir.path().join(expected));
        }
        assert_eq!(fs::read(dir.path().join("81038409.mp4")).unwrap(), b"first");
    }

    #[test]
    fn a_recording_by_hand_is_named_after_the_game_and_when_it_began() {
        let dir = tempfile::tempdir().unwrap();
        let began = LocalTime {
            year: 2026,
            month: 12,
            day: 10,
            hour: 14,
            minute: 3,
            second: 22,
        };
        let names = [
            (Some("Deadlock"), "Deadlock 2026-12-10 14.03.22.mp4"),
            (None, "Recording 2026-12-10 14.03.22.mp4"),
            (Some("Deadlock"), "Deadlock 2026-12-10 14.03.22 (2).mp4"),
            (
                Some("Half-Life: Alyx"),
                "Half-Life_ Alyx 2026-12-10 14.03.22.mp4",
            ),
        ];
        for (game, expected) in names {
            let recording = dir.path().join("recording-1.mp4");
            fs::write(&recording, b"x").unwrap();

            let named = name_recording_by_hand(&recording, game, began).unwrap();

            assert_eq!(named, dir.path().join(expected));
        }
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
