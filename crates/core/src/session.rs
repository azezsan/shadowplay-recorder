//! The lifecycle of a match and of a play session: decides when to start
//! and stop a recording.
//!
//! Driven entirely from outside, with no clock or I/O of its own:
//! `on_game` names the game being followed, `on_running` reports whether
//! its process exists, `on_event` feeds its detector's events,
//! `start_play_session` says a game without a detector is in front, and
//! `tick` advances the timers. `now` is a monotonic time; wall-clock times are only used to compare against file
//! modification times.
//!
//! Rules it enforces:
//! - Recording starts only when a recordable map loads inside a match.
//! - The recorder is asked whether the recording has started on every tick
//!   until it has, or the recorder gives up.
//! - A recording that ends by itself during a match is saved under the
//!   match id and a new one is started, a few times a match at most.
//! - The stop is delayed after the match ends to capture the post-match
//!   screen.
//! - The finished file is named whatever the recorder: with the game, the
//!   start and the match id in the game's own folder (`recording_name`) or,
//!   for a recorder that saves in one folder only, after the match id.
//! - A play session is recorded from `start_play_session` until the game
//!   closes or another game takes its place. Its start and a recording that
//!   ends by itself are handled as a match's are, and its file is named
//!   with the game and the play session's start.
//! - Every recording saved is handed over once, with what it is of
//!   (`take_saved`).
//!
//! How a recording is started and confirmed is the recorder's business; see
//! `recorder` for the interface.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use jiff::tz::TimeZone;

use crate::detector::GameEvent;
use crate::game::GameIdentity;
use crate::recorder::{Recorder, StartState, name_recording};
use crate::recording_name;

/// Consecutive missed process polls before the game counts as closed.
const MISSES_BEFORE_EXIT: u32 = 2;
/// How many times in one match a recording that ended by itself is started
/// again. Each one leaves a file, so a recorder that keeps failing cannot
/// fill the folder with pieces.
const RESTARTS_A_MATCH: u32 = 2;

/// The game's window, as far as the session cares.
pub trait GameWindow {
    /// Takes `game`'s window as the one to act on from now on.
    fn follow(&mut self, game: &GameIdentity);
    /// Brings the game to the foreground. Best effort: returns whether it
    /// worked, and a refusal must not stall anything.
    fn focus(&mut self) -> bool;
    fn is_foreground(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Bring the game to the foreground when a match starts.
    pub focus_on_match_start: bool,
    /// Keep recording this long after the match ends.
    pub stop_delay: Duration,
    /// The game being followed is recorded automatically. While false no
    /// match of it is recorded.
    pub automatic: bool,
    /// The user's clock, which the start in a recording's name is read on.
    pub zone: TimeZone,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            focus_on_match_start: true,
            stop_delay: Duration::from_secs(10),
            automatic: true,
            zone: TimeZone::system(),
        }
    }
}

/// A recording the session saved and named, and what it is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRecording {
    /// Where the file is now.
    pub path: PathBuf,
    /// The game's name as the app knows it, which its folder's name may
    /// differ from.
    pub game: String,
    /// When the match or the play session started.
    pub started: SystemTime,
    /// `None` for a play session's recording.
    pub match_id: Option<String>,
}

/// What the session is doing, for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// The game is not running.
    Idle,
    /// The game is running, outside a match.
    GameRunning,
    /// In a match that is not being recorded (not a recordable map, or the
    /// recording never started).
    InMatch,
    /// A recording was asked for and has not started yet.
    Starting,
    /// A recording is running for the current match or play session.
    Recording,
    /// The match ended and the recording is kept running for the stop delay.
    Finishing,
}

struct PendingStop {
    at: Duration,
    match_id: String,
    since: SystemTime,
}

struct Match {
    id: String,
    started: SystemTime,
    /// A recordable map loaded, so a recording was asked for.
    entered: bool,
    /// How many times its recording was started again after ending by
    /// itself.
    restarts: u32,
}

/// One run of a game without a detector, from its recording being asked
/// for.
struct PlaySession {
    started: SystemTime,
    /// How many times its recording was started again after ending by
    /// itself.
    restarts: u32,
}

pub struct Session<R: Recorder, W: GameWindow> {
    pub config: SessionConfig,
    /// The name of the game being followed, for the activity.
    game: String,
    recorder: R,
    window: W,
    running: bool,
    misses: u32,
    current: Option<Match>,
    /// The play session of a game without a detector. It stays, recorded or
    /// not, until the game closes, so a start that failed is not asked for
    /// again and again.
    play: Option<PlaySession>,
    /// A recording is running for the current (or just-ended) match, or for
    /// the play session.
    recording: bool,
    /// A recording was asked for and the recorder has not said how it went.
    starting: bool,
    stop: Option<PendingStop>,
    /// The recordings saved since `take_saved` was last called.
    saved: Vec<SavedRecording>,
}

impl<R: Recorder, W: GameWindow> Session<R, W> {
    pub fn new(config: SessionConfig, recorder: R, window: W) -> Self {
        Self {
            config,
            game: "The game".to_string(),
            recorder,
            window,
            running: false,
            misses: 0,
            current: None,
            play: None,
            recording: false,
            starting: false,
            stop: None,
            saved: Vec::new(),
        }
    }

    /// The recordings saved and named since the last call.
    pub fn take_saved(&mut self) -> Vec<SavedRecording> {
        std::mem::take(&mut self.saved)
    }

    pub fn recorder(&self) -> &R {
        &self.recorder
    }

    pub fn recorder_mut(&mut self) -> &mut R {
        &mut self.recorder
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn match_id(&self) -> Option<&str> {
        self.current.as_ref().map(|m| m.id.as_str())
    }

    /// When the recording in progress began to be asked for: any recording
    /// file modified since then is it. `None` when nothing is being recorded
    /// or started.
    pub fn recording_since(&self) -> Option<SystemTime> {
        match (&self.stop, &self.current) {
            (Some(stop), _) => Some(stop.since),
            (None, Some(current)) if current.entered => Some(current.started),
            (None, None) if self.recording || self.starting => {
                self.play.as_ref().map(|play| play.started)
            }
            _ => None,
        }
    }

    /// The game has a play session, recorded or not.
    pub fn in_play_session(&self) -> bool {
        self.play.is_some()
    }

    /// Starts the play session of the game being followed, which has no
    /// detector, and asks for its recording. Call it once the game is
    /// running and in front. Does nothing in a play session or a match.
    pub fn start_play_session(&mut self, now: Duration, wall: SystemTime) {
        if !self.running || self.play.is_some() || self.current.is_some() {
            return;
        }
        log::info!("{} is in front; starting the recording", self.game);
        self.play = Some(PlaySession {
            started: wall,
            restarts: 0,
        });
        self.begin_start(wall, now);
    }

    /// Ends the play session while the game runs on, saving its recording.
    /// A new one may be started afterwards.
    pub fn end_play_session(&mut self) {
        if let Some(play) = self.play.take() {
            self.cancel_start();
            self.stop_and_name(None, play.started);
        }
    }

    /// Another game takes this one's place while this one still runs:
    /// whatever is in progress ends as if the game had closed.
    pub fn on_replaced(&mut self) {
        if !self.running {
            return;
        }
        self.running = false;
        self.misses = 0;
        log::info!("{} is no longer followed", self.game);
        self.game_exit();
    }

    pub fn phase(&self) -> Phase {
        if !self.running {
            Phase::Idle
        } else if self.starting {
            Phase::Starting
        } else if self.stop.is_some() {
            Phase::Finishing
        } else if self.recording {
            Phase::Recording
        } else if self.current.is_some() {
            Phase::InMatch
        } else {
            Phase::GameRunning
        }
    }

    /// Names the game whose process `on_running` reports on from now on.
    /// Call it only while no game is running.
    pub fn on_game(&mut self, game: &GameIdentity) {
        self.game = game.name.to_string();
        self.window.follow(game);
        self.recorder.follow(game);
    }

    /// Reports a process poll. Returns true when the game has just closed.
    pub fn on_running(&mut self, running: bool) -> bool {
        if running {
            self.misses = 0;
            if !self.running {
                self.running = true;
                log::info!("{} is running", self.game);
            }
            return false;
        }
        if !self.running {
            return false;
        }
        self.misses += 1;
        if self.misses < MISSES_BEFORE_EXIT {
            return false;
        }
        self.running = false;
        self.misses = 0;
        log::info!("{} closed", self.game);
        self.game_exit();
        true
    }

    pub fn on_event(&mut self, event: GameEvent, now: Duration, wall: SystemTime) {
        match event {
            GameEvent::MatchStarted { match_id } => {
                if self.current.is_some() {
                    return;
                }
                log::info!("match {match_id} started");
                self.current = Some(Match {
                    id: match_id,
                    started: wall,
                    entered: false,
                    restarts: 0,
                });
                // A match was just found while the player is likely in
                // another window.
                if self.config.focus_on_match_start {
                    self.window.focus();
                }
            }
            GameEvent::MapLoaded { map, recordable } => {
                let Some(current) = &mut self.current else {
                    return;
                };
                if current.entered || !recordable {
                    return;
                }
                if !self.config.automatic {
                    log::info!(
                        "automatic recording is off for {}; the match is not recorded",
                        self.game
                    );
                    return;
                }
                current.entered = true;
                let since = current.started;
                log::info!("recordable map {map:?} loaded; starting the recording");
                self.begin_start(since, now);
            }
            GameEvent::MatchEnded => {
                let Some(ended) = self.current.take() else {
                    return;
                };
                log::info!("match {} ended", ended.id);
                self.cancel_start();
                if ended.entered {
                    self.begin_stop(ended, now);
                } else {
                    log::info!("the match was not on a recordable map; nothing to save");
                }
            }
        }
    }

    /// Advances the start of a recording and the delayed stop.
    pub fn tick(&mut self, now: Duration) {
        if self.stop.as_ref().is_some_and(|s| now >= s.at) {
            self.flush_stop();
        }
        if self.starting {
            match self.recorder.start_state(now) {
                StartState::Starting => {}
                StartState::Started => {
                    self.recording = true;
                    self.starting = false;
                }
                StartState::Failed => self.starting = false,
            }
        } else if self.recording && self.recorder.start_state(now) == StartState::Failed {
            self.recording_ended(now);
        }
    }

    /// The recording ended by itself: saves what there is of it and, while
    /// the match or the play session goes on, starts a new one.
    fn recording_ended(&mut self, now: Duration) {
        // Ended inside the stop delay: the match is over, so this is all.
        if self.stop.is_some() {
            return self.flush_stop();
        }
        // The match it is of, what it records in words, when that began,
        // and how often its recording was started again.
        let (match_id, of, since, restarts) = if let Some(current) = &mut self.current {
            let of = format!("match {}", current.id);
            (
                Some(current.id.clone()),
                of,
                current.started,
                &mut current.restarts,
            )
        } else if let Some(play) = &mut self.play {
            (None, self.game.clone(), play.started, &mut play.restarts)
        } else {
            self.recording = false;
            return;
        };
        let again = *restarts < RESTARTS_A_MATCH;
        *restarts += 1;
        self.stop_and_name(match_id.as_deref(), since);
        if again {
            log::info!("starting a new recording of {of}");
            self.begin_start(since, now);
        } else {
            log::warn!("the recording of {of} ended by itself again; it is not restarted");
        }
    }

    fn begin_start(&mut self, since: SystemTime, now: Duration) {
        // Finish the previous match's delayed stop first, so a new recording
        // never starts on top of the old one.
        self.flush_stop();
        self.recorder.start(since, now);
        self.starting = true;
    }

    fn cancel_start(&mut self) {
        if std::mem::take(&mut self.starting) {
            log::info!("stopped retrying the start");
        }
    }

    fn begin_stop(&mut self, ended: Match, now: Duration) {
        self.stop = Some(PendingStop {
            at: now + self.config.stop_delay,
            match_id: ended.id,
            since: ended.started,
        });
        if self.config.stop_delay.is_zero() {
            self.flush_stop();
        } else {
            log::info!("stopping the recording in {:?}", self.config.stop_delay);
        }
    }

    fn flush_stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            self.stop_and_name(Some(&stop.match_id), stop.since);
        }
    }

    /// Stops the recording and names its file. `match_id` is the match it
    /// is of, `None` for a play session's; `started` is when that match or
    /// play session started.
    fn stop_and_name(&mut self, match_id: Option<&str>, started: SystemTime) {
        let stopped = self.recorder.stop();
        self.recording = false;
        // Nothing was recording, so there is no file to wait for.
        if !stopped {
            return;
        }
        let Some(file) = self.recorder.finished_file() else {
            return;
        };
        let named = if self.recorder.capabilities().game_folders {
            recording_name::file(&file, &self.game, started, &self.config.zone, match_id)
                .inspect(|path| {
                    // The game's folder is part of where it went.
                    let folder = path.parent().and_then(|folder| folder.file_name());
                    log::info!(
                        "recording saved as {:?} in the folder {:?}",
                        path.file_name().unwrap_or_default(),
                        folder.unwrap_or_default()
                    );
                })
        } else {
            name_recording(&file, match_id.unwrap_or(&self.game)).inspect(|path| {
                log::info!(
                    "recording saved as {:?}",
                    path.file_name().unwrap_or_default()
                );
            })
        };
        if let Some(path) = named {
            self.saved.push(SavedRecording {
                path,
                game: self.game.clone(),
                started,
                match_id: match_id.map(str::to_string),
            });
        }
    }

    /// Ends whatever is in progress right away, as the app quits: stops
    /// retrying the start, and saves a recording now instead of waiting out
    /// the rest of the stop delay or the match.
    pub fn end_now(&mut self) {
        self.game_exit();
    }

    fn game_exit(&mut self) {
        // The game is gone: stop retrying, and save now instead of waiting
        // out the rest of the stop delay.
        self.cancel_start();
        if self.stop.is_some() {
            self.flush_stop();
        } else if let Some(current) = self.current.take()
            && current.entered
        {
            self.stop_and_name(Some(&current.id), current.started);
        }
        self.current = None;
        self.end_play_session();
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::GameWindow;
    use crate::game::GameIdentity;

    #[derive(Clone)]
    pub struct FakeWindow {
        pub focuses: Rc<Cell<u32>>,
        pub foreground: bool,
        pub focus_works: bool,
    }

    impl FakeWindow {
        pub fn in_front() -> Self {
            Self {
                focuses: Rc::default(),
                foreground: true,
                focus_works: true,
            }
        }

        pub fn behind() -> Self {
            Self {
                foreground: false,
                ..Self::in_front()
            }
        }
    }

    impl GameWindow for FakeWindow {
        fn follow(&mut self, _game: &GameIdentity) {}

        fn focus(&mut self) -> bool {
            self.focuses.set(self.focuses.get() + 1);
            self.focus_works
        }

        fn is_foreground(&self) -> bool {
            self.foreground
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::testing::FakeWindow;
    use super::*;
    use crate::game::DEADLOCK;
    use crate::recording_name::testing::eighth_of_december;
    use crate::recorder::testing::{Call, FakeRecorder};

    type TestSession = Session<FakeRecorder, FakeWindow>;

    fn config() -> SessionConfig {
        SessionConfig {
            focus_on_match_start: true,
            stop_delay: Duration::ZERO,
            automatic: true,
            zone: TimeZone::UTC,
        }
    }

    /// A session whose recorder saves each game's recordings in a folder of
    /// the game's own, as the built-in recorder does.
    fn session_with_game_folders(folder: &Path) -> TestSession {
        let mut recorder = FakeRecorder::new();
        recorder.capabilities.game_folders = true;
        recorder.capabilities.play_sessions = true;
        let mut s = session_with(folder, recorder, config(), FakeWindow::in_front());
        s.on_game(&DEADLOCK);
        s
    }

    /// Runs a match that started on 8 December 2026 at 19:03:00 UTC up to a
    /// recording that has started.
    fn record_on_the_eighth(s: &mut TestSession, id: &str) {
        let wall = eighth_of_december();
        s.on_running(true);
        s.on_event(started(id), secs(100.0), wall);
        s.on_event(map("start"), secs(100.0), wall);
        s.tick(secs(100.0));
        s.tick(secs(101.0));
        assert_eq!(s.phase(), Phase::Recording);
    }

    #[test]
    fn a_match_recording_goes_in_the_games_folder_named_with_game_start_and_match_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_with_game_folders(dir.path());
        record_on_the_eighth(&mut s, "81038409");

        // The name carries the match's start, not the time it was saved.
        s.on_event(GameEvent::MatchEnded, secs(2000.0), SystemTime::now());

        let saved = dir
            .path()
            .join("Deadlock")
            .join("Deadlock 2026-12-08 19-03-00 match 81038409.mp4");
        assert!(saved.exists());
        assert!(!dir.path().join(FakeRecorder::IN_PROGRESS).exists());
        assert_eq!(
            s.take_saved(),
            [SavedRecording {
                path: saved,
                game: "Deadlock".into(),
                started: eighth_of_december(),
                match_id: Some("81038409".into()),
            }]
        );
        assert_eq!(s.take_saved(), [], "handed over once");
    }

    #[test]
    fn a_play_sessions_recording_is_named_with_the_game_and_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_with_game_folders(dir.path());
        s.on_game(&GameIdentity {
            name: "Hollow: Mole".into(),
            process: "mole.exe".into(),
            steam_app_id: None,
        });
        s.on_running(true);
        s.start_play_session(secs(100.0), eighth_of_december());
        s.tick(secs(100.0));
        s.tick(secs(101.0));

        s.on_running(false);
        s.on_running(false);

        let saved = dir
            .path()
            .join("Hollow Mole")
            .join("Hollow Mole 2026-12-08 19-03-00.mp4");
        assert!(saved.exists());
        let handed = s.take_saved();
        assert_eq!(handed[0].path, saved);
        assert_eq!(handed[0].game, "Hollow: Mole");
        assert_eq!(handed[0].match_id, None);
    }

    #[test]
    fn the_parts_of_one_match_are_numbered_under_the_same_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_with_game_folders(dir.path());
        record_on_the_eighth(&mut s, "44");

        s.recorder_mut().end_recording();
        s.tick(secs(200.0));
        s.tick(secs(201.0));
        s.tick(secs(202.0));
        s.on_event(GameEvent::MatchEnded, secs(300.0), SystemTime::now());

        let folder = dir.path().join("Deadlock");
        assert!(
            folder
                .join("Deadlock 2026-12-08 19-03-00 match 44.mp4")
                .exists()
        );
        assert!(
            folder
                .join("Deadlock 2026-12-08 19-03-00 match 44 (2).mp4")
                .exists()
        );
        assert_eq!(s.take_saved().len(), 2);
    }

    #[test]
    fn a_recording_in_shadowplays_folder_is_still_named_after_its_match_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        record_on_the_eighth(&mut s, "81038409");

        s.on_event(GameEvent::MatchEnded, secs(102.0), SystemTime::now());

        let saved = dir.path().join("81038409.mp4");
        assert!(saved.exists());
        assert_eq!(s.take_saved()[0].path, saved);
    }

    fn session_with(
        folder: &Path,
        mut recorder: FakeRecorder,
        config: SessionConfig,
        window: FakeWindow,
    ) -> TestSession {
        recorder.set_recordings_folder(folder);
        Session::new(config, recorder, window)
    }

    fn session(folder: &Path, config: SessionConfig) -> TestSession {
        session_with(folder, FakeRecorder::new(), config, FakeWindow::in_front())
    }

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    fn started(id: &str) -> GameEvent {
        GameEvent::MatchStarted {
            match_id: id.into(),
        }
    }

    fn map(name: &str) -> GameEvent {
        GameEvent::MapLoaded {
            map: name.into(),
            recordable: name == "start",
        }
    }

    fn calls(s: &TestSession) -> &[Call] {
        &s.recorder().calls
    }

    /// Runs a match up to a recording that has started.
    fn record(s: &mut TestSession, id: &str) {
        let wall = SystemTime::now();
        s.on_running(true);
        s.on_event(started(id), secs(100.0), wall);
        s.on_event(map("start"), secs(100.0), wall);
        s.tick(secs(100.0));
        s.tick(secs(101.0));
        assert_eq!(s.phase(), Phase::Recording);
    }

    #[test]
    fn tells_the_recorder_which_game_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        assert_eq!(s.recorder().following, None);
        s.on_game(&DEADLOCK);
        assert_eq!(s.recorder().following.as_deref(), Some("Deadlock"));
    }

    #[test]
    fn records_a_real_match() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        let wall = SystemTime::now();

        s.on_running(true);
        assert_eq!(s.phase(), Phase::GameRunning);
        s.on_event(started("81038409"), secs(100.0), wall);
        assert_eq!(s.phase(), Phase::InMatch, "waiting for the map");
        assert!(calls(&s).is_empty(), "nothing is asked for before the map");
        s.on_event(map("start"), secs(100.0), wall);
        assert_eq!(s.phase(), Phase::Starting);
        assert_eq!(calls(&s), [Call::Start]);

        s.tick(secs(100.0));
        assert_eq!(s.phase(), Phase::Starting, "not started yet");
        s.tick(secs(101.0));
        assert_eq!(
            s.phase(),
            Phase::Recording,
            "once the recorder says it started"
        );
        assert_eq!(calls(&s), [Call::Start], "asked for once");

        s.on_event(GameEvent::MatchEnded, secs(102.0), wall);
        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert_eq!(s.phase(), Phase::GameRunning);
        assert!(dir.path().join("81038409.mp4").exists());
        assert!(!dir.path().join(FakeRecorder::IN_PROGRESS).exists());
    }

    #[test]
    fn a_recording_that_never_starts_leaves_the_match_unrecorded() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = FakeRecorder::new();
        recorder.starts = false;
        let mut s = session_with(dir.path(), recorder, config(), FakeWindow::in_front());
        let wall = SystemTime::now();

        s.on_running(true);
        s.on_event(started("8"), secs(100.0), wall);
        s.on_event(map("start"), secs(100.0), wall);
        s.tick(secs(100.0));
        assert_eq!(s.phase(), Phase::InMatch, "gave up, still in the match");

        s.on_event(GameEvent::MatchEnded, secs(111.0), wall);
        assert_eq!(s.recorder().stops(), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(s.phase(), Phase::GameRunning);
    }

    #[test]
    fn a_match_that_ends_while_starting_still_saves_what_was_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        let wall = SystemTime::now();

        s.on_running(true);
        s.on_event(started("12"), secs(100.0), wall);
        s.on_event(map("start"), secs(100.0), wall);
        s.tick(secs(100.0));
        assert_eq!(s.phase(), Phase::Starting);

        s.on_event(GameEvent::MatchEnded, secs(101.0), wall);
        assert_eq!(s.phase(), Phase::GameRunning);
        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert!(dir.path().join("12.mp4").exists());
    }

    #[test]
    fn a_recording_that_ends_by_itself_is_saved_and_a_new_one_started() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        record(&mut s, "44");

        s.recorder_mut().end_recording();
        s.tick(secs(200.0));

        assert!(dir.path().join("44.mp4").exists(), "what was recorded");
        assert_eq!(calls(&s), [Call::Start, Call::Stop, Call::Start]);
        assert_eq!(s.phase(), Phase::Starting);
        s.tick(secs(201.0));
        s.tick(secs(202.0));
        assert_eq!(s.phase(), Phase::Recording);

        s.on_event(GameEvent::MatchEnded, secs(300.0), SystemTime::now());
        assert!(dir.path().join("44 (2).mp4").exists(), "the rest of it");
        assert!(dir.path().join("44.mp4").exists());
    }

    #[test]
    fn a_recording_that_keeps_ending_is_not_restarted_for_ever() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        record(&mut s, "45");

        for round in 0..5 {
            s.recorder_mut().end_recording();
            for tick in 0..3 {
                s.tick(secs(200.0 + f64::from(round * 10 + tick)));
            }
        }

        assert_eq!(s.phase(), Phase::InMatch);
        assert_eq!(s.recorder().stops(), 3, "the first and two restarts");
        assert_eq!(calls(&s).len(), 6);
    }

    #[test]
    fn a_recording_that_ends_inside_the_stop_delay_is_just_saved() {
        let dir = tempfile::tempdir().unwrap();
        let config = SessionConfig {
            stop_delay: Duration::from_secs(10),
            ..config()
        };
        let mut s = session(dir.path(), config);
        record(&mut s, "46");
        s.on_event(GameEvent::MatchEnded, secs(102.0), SystemTime::now());

        s.recorder_mut().end_recording();
        s.tick(secs(103.0));

        assert!(dir.path().join("46.mp4").exists());
        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert_eq!(s.phase(), Phase::GameRunning);
    }

    #[test]
    fn skips_a_map_that_is_not_recordable() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        let wall = SystemTime::now();

        s.on_running(true);
        s.on_event(started("999"), secs(100.0), wall);
        s.on_event(map("sandbox"), secs(100.0), wall);
        s.tick(secs(100.0));
        assert_eq!(s.phase(), Phase::InMatch);
        s.on_event(GameEvent::MatchEnded, secs(101.0), wall);
        assert!(calls(&s).is_empty());
    }

    #[test]
    fn ignores_a_map_load_outside_a_match() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        s.on_running(true);
        s.on_event(map("start"), secs(100.0), SystemTime::now());
        s.tick(secs(100.0));
        assert_eq!(s.phase(), Phase::GameRunning);
        assert!(calls(&s).is_empty());
    }

    #[test]
    fn saves_the_recording_when_the_game_closes_mid_match() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        record(&mut s, "555");

        assert!(!s.on_running(false), "one missed poll is not an exit");
        assert!(s.is_running());
        assert!(s.on_running(false), "two missed polls are");
        assert_eq!(s.phase(), Phase::Idle);
        assert_eq!(s.recorder().stops(), 1);
        assert!(dir.path().join("555.mp4").exists());
    }

    #[test]
    fn delays_the_stop_after_the_match_ends() {
        let dir = tempfile::tempdir().unwrap();
        let config = SessionConfig {
            stop_delay: Duration::from_secs(10),
            ..config()
        };
        let mut s = session(dir.path(), config);
        record(&mut s, "77");

        s.on_event(GameEvent::MatchEnded, secs(102.0), SystemTime::now());
        assert_eq!(s.phase(), Phase::Finishing);
        s.tick(secs(111.0));
        assert_eq!(s.recorder().stops(), 0, "still inside the delay");
        s.tick(secs(112.0));
        assert_eq!(s.recorder().stops(), 1);
        assert!(dir.path().join("77.mp4").exists());
    }

    #[test]
    fn closing_the_game_flushes_a_delayed_stop() {
        let dir = tempfile::tempdir().unwrap();
        let config = SessionConfig {
            stop_delay: Duration::from_secs(10),
            ..config()
        };
        let mut s = session(dir.path(), config);
        record(&mut s, "88");

        s.on_event(GameEvent::MatchEnded, secs(102.0), SystemTime::now());
        s.on_running(false);
        s.on_running(false);
        assert_eq!(s.recorder().stops(), 1);
        assert!(dir.path().join("88.mp4").exists());
    }

    #[test]
    fn a_new_match_flushes_the_previous_delayed_stop() {
        let dir = tempfile::tempdir().unwrap();
        let config = SessionConfig {
            stop_delay: Duration::from_secs(60),
            ..config()
        };
        let mut s = session(dir.path(), config);
        record(&mut s, "1");
        let wall = SystemTime::now();

        s.on_event(GameEvent::MatchEnded, secs(102.0), wall);
        s.on_event(started("2"), secs(103.0), wall);
        s.on_event(map("start"), secs(104.0), wall);
        assert_eq!(calls(&s), [Call::Start, Call::Stop, Call::Start]);
        assert!(dir.path().join("1.mp4").exists());
        assert_eq!(s.phase(), Phase::Starting);
    }

    #[test]
    fn focuses_the_game_once_when_a_match_starts() {
        let dir = tempfile::tempdir().unwrap();
        let window = FakeWindow::in_front();
        let focuses = window.focuses.clone();
        let mut s = session_with(dir.path(), FakeRecorder::new(), config(), window);
        let wall = SystemTime::now();

        s.on_running(true);
        s.on_event(started("31337"), secs(100.0), wall);
        s.on_event(started("31337"), secs(101.0), wall);
        s.on_event(map("start"), secs(102.0), wall);
        s.tick(secs(102.0));
        s.on_event(GameEvent::MatchEnded, secs(103.0), wall);
        assert_eq!(focuses.get(), 1);
    }

    #[test]
    fn never_focuses_when_the_setting_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let window = FakeWindow::behind();
        let focuses = window.focuses.clone();
        let config = SessionConfig {
            focus_on_match_start: false,
            ..config()
        };
        let mut s = session_with(dir.path(), FakeRecorder::new(), config, window);
        let wall = SystemTime::now();

        s.on_running(true);
        s.on_event(started("1"), secs(100.0), wall);
        s.on_event(map("start"), secs(100.0), wall);
        s.tick(secs(100.0));
        assert_eq!(focuses.get(), 0);
        assert_eq!(calls(&s), [Call::Start]);
    }
}
