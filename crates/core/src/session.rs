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
//! - The finished file is named after the match id, whatever the recorder.
//! - A play session is recorded from `start_play_session` until the game
//!   closes or another game takes its place. Its start and a recording that
//!   ends by itself are handled as a match's are, and its file is named
//!   with the game and the play session's start.
//! - The finished file is named whatever the recorder: with the game, the
//!   start and the match id in the game's own folder (`recording_name`) or,
//!   for a recorder that saves in one folder only, after the match id.
//! - A recording can be started and stopped by hand, with the record key or
//!   the tray, whether or not a game runs. One started by hand is stopped
//!   only by hand, by the app quitting, or by the recorder itself (the disk
//!   filling up): a match starting or ending and the game closing leave it
//!   alone. It is named after the game and the time it began.
//! - A second press within a second of starting by hand is ignored, so a
//!   key that bounces does not stop what it just began.
//! - Pressed while a match is being recorded, the record key stops that
//!   recording now, and the rest of the match is not recorded.
//! - A play session leaves a recording started by hand alone too, and the
//!   record key ends a play session's recording for the rest of it.
//! - A recording can be paused and resumed, staying one file, by a recorder
//!   that can pause.
//! - A moment can be marked in the recording in progress. A mark is how far
//!   into the video the moment is, so paused time does not count.
//!
//! How a recording is started and confirmed is the recorder's business; see
//! `recorder` for the interface.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use jiff::tz::TimeZone;

use crate::detector::GameEvent;
use crate::game::GameIdentity;
use crate::platform::{self, LocalTime};
use crate::recorder::{Recorder, StartState, name_recording, name_recording_by_hand};
use crate::recording_name;

/// Consecutive missed process polls before the game counts as closed.
const MISSES_BEFORE_EXIT: u32 = 2;
/// How many times in one match a recording that ended by itself is started
/// again. Each one leaves a file, so a recorder that keeps failing cannot
/// fill the folder with pieces.
const RESTARTS_A_MATCH: u32 = 2;
/// A press of the record key this soon after the press that started a
/// recording is the same finger, and is ignored.
const SECOND_PRESS_WITHIN: Duration = Duration::from_secs(1);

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

    // Names (#38).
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
    /// The player stopped its recording by hand, or was recording by hand
    /// when it could have started: the rest of it is not recorded.
    left: bool,
}

/// A recording started by hand.
struct ByHand {
    /// What the PC's clock showed when it was asked for; it is named
    /// after this.
    began: LocalTime,
    since: SystemTime,
    asked_at: Duration,
    /// How many times it was started again after ending by itself.
    restarts: u32,
}

/// The recording that runs.
struct Progress {
    began: Duration,
    paused_at: Option<Duration>,
    /// How long it was paused for, not counting a pause still on.
    paused_for: Duration,
    marks: Vec<Duration>,
}

impl Progress {
    /// How much video there is at `now`.
    fn recorded(&self, now: Duration) -> Duration {
        self.paused_at
            .unwrap_or(now)
            .saturating_sub(self.began)
            .saturating_sub(self.paused_for)
    }
}

/// What a finished recording is of, which is what it is named after.
enum Of<'a> {
    /// A match, with its id and when it started.
    Match(&'a str, SystemTime),
    /// A play session, with when it started.
    Play(SystemTime),
    /// Started by hand: what the PC's clock showed then, and the moment.
    ByHand(LocalTime, SystemTime),
}

/// The folder and name of a recording made while no game runs, where the
/// recordings folder holds one folder per game.
pub const NO_GAME: &str = "Desktop";

/// A recording that was stopped and saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// Where the file is now, under its final name. If it could not be
    /// named it is where the recorder wrote it.
    pub file: PathBuf,
    /// The moments marked in it, each as how far into the video it is.
    pub marks: Vec<Duration>,

    // What the recording is of (#38).
    /// The game's name as the app knows it, which its folder's name may
    /// differ from. `None` for a recording made by hand while no game ran.
    pub game: Option<String>,
    /// When the match, the play session or the recording by hand started.
    pub started: SystemTime,
    /// `None` unless it is a match's recording.
    pub match_id: Option<String>,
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
    /// The recording asked for or running was started by hand.
    by_hand: Option<ByHand>,
    /// Set while a recording runs.
    progress: Option<Progress>,
    /// The recordings saved since `take_saved` was last called.
    saved: Vec<Saved>,
    /// What the PC's clock shows now. A recording started by hand is named
    /// after it.
    pub clock: fn() -> LocalTime,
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
            by_hand: None,
            progress: None,
            saved: Vec::new(),
            clock: platform::local_now,
        }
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
        if let Some(by_hand) = &self.by_hand {
            return Some(by_hand.since);
        }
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
        self.play = Some(PlaySession {
            started: wall,
            restarts: 0,
        });
        // What records was started by hand and stays the hand's: the play
        // session goes unrecorded, also after that recording is stopped.
        if self.by_hand.is_some() {
            return;
        }
        log::info!("{} is in front; starting the recording", self.game);
        self.begin_start(wall, now);
    }

    /// Ends the play session while the game runs on, saving its recording.
    /// A new one may be started afterwards.
    pub fn end_play_session(&mut self) {
        if let Some(play) = self.play.take() {
            // A recording started by hand during the session is not its.
            if self.by_hand.is_some() {
                return;
            }
            self.cancel_start();
            self.stop_and_save(Of::Play(play.started));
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
        // A recording by hand needs no game.
        if self.by_hand.is_some() {
            return match self.starting {
                true => Phase::Starting,
                false => Phase::Recording,
            };
        }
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
                    left: false,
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
                if current.entered || current.left || !recordable {
                    return;
                }
                if self.by_hand.is_some() {
                    current.left = true;
                    log::info!(
                        "recordable map {map:?} loaded; the recording started by hand goes on, \
                         and the match gets none of its own"
                    );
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
                } else if !ended.left {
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
                    self.progress = Some(Progress {
                        began: now,
                        paused_at: None,
                        paused_for: Duration::ZERO,
                        marks: Vec::new(),
                    });
                }
                StartState::Failed => {
                    self.starting = false;
                    if self.by_hand.take().is_some() {
                        log::warn!("the recording started by hand did not start");
                    }
                }
            }
        } else if self.recording && self.recorder.start_state(now) == StartState::Failed {
            self.recording_ended(now);
        }
    }

    /// The recording ended by itself: saves what there is of it and, while
    /// the match or the play session goes on, starts a new one.
    fn recording_ended(&mut self, now: Duration) {
        if let Some(by_hand) = &mut self.by_hand {
            let again = by_hand.restarts < RESTARTS_A_MATCH;
            by_hand.restarts += 1;
            let (began, since) = (by_hand.began, by_hand.since);
            self.stop_and_save(Of::ByHand(began, since));
            if again {
                log::info!("the recording started by hand ended by itself; starting a new one");
                self.begin_start(since, now);
            } else {
                log::warn!("the recording started by hand ended by itself again; it is over");
                self.by_hand = None;
            }
            return;
        }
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
        self.stop_and_save(match &match_id {
            Some(id) => Of::Match(id, since),
            None => Of::Play(since),
        });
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
        // A start asked for by hand is not the match's to end.
        if self.by_hand.is_some() {
            return;
        }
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
            self.stop_and_save(Of::Match(&stop.match_id, stop.since));
        }
    }

    /// Stops the recording and names its file after what it is `of`.
    fn stop_and_save(&mut self, of: Of) {
        let stopped = self.recorder.stop();
        self.recording = false;
        let marks = self.progress.take().map(|progress| progress.marks);
        // Nothing was recording, so there is no file to wait for.
        if !stopped {
            return;
        }
        let Some(file) = self.recorder.finished_file() else {
            return;
        };
        // A match's or a play session's is the followed game's; one made
        // by hand is the game's that runs, if one does.
        let game = match of {
            Of::ByHand(..) if !self.running => None,
            _ => Some(self.game.clone()),
        };
        let (started, match_id) = match of {
            Of::Match(id, started) => (started, Some(id)),
            Of::Play(started) | Of::ByHand(_, started) => (started, None),
        };
        let named = if self.recorder.capabilities().game_folders {
            let game = game.as_deref().unwrap_or(NO_GAME);
            recording_name::file(&file, game, started, &self.config.zone, match_id)
        } else {
            match of {
                Of::Match(id, _) => name_recording(&file, id),
                Of::Play(_) => name_recording(&file, &self.game),
                Of::ByHand(began, _) => name_recording_by_hand(&file, game.as_deref(), began),
            }
        };
        if let Some(path) = &named {
            log::info!(
                "recording saved as {:?}",
                path.strip_prefix(file.parent().unwrap_or(&file))
                    .unwrap_or(path)
            );
        }
        self.saved.push(Saved {
            file: named.unwrap_or(file),
            marks: marks.unwrap_or_default(),
            game,
            started,
            match_id: match_id.map(str::to_string),
        });
    }

    /// Ends whatever is in progress right away, as the app quits: stops
    /// retrying the start, and saves a recording now instead of waiting out
    /// the rest of the stop delay or the match.
    pub fn end_now(&mut self) {
        self.stop_by_hand();
        self.game_exit();
    }

    /// The record key, or the tray's item: starts a recording by hand, or
    /// stops whatever is recording.
    pub fn toggle_recording(&mut self, now: Duration, wall: SystemTime) {
        if let Some(by_hand) = &self.by_hand {
            if now.saturating_sub(by_hand.asked_at) < SECOND_PRESS_WITHIN {
                log::info!("a second press within a second of starting was ignored");
                return;
            }
            log::info!("stopping the recording, by hand");
            return self.stop_by_hand();
        }
        if self.stop.is_some() {
            log::info!("saving the recording now, by hand");
            return self.flush_stop();
        }
        if self.recording || self.starting {
            // Of a match, or of a play session, which is named after the
            // game and not recorded again until the game closes.
            let name = match self.match_id() {
                Some(id) => id.to_string(),
                None => self.game.clone(),
            };
            log::info!("stopping the recording of {name}, by hand");
            self.cancel_start();
            let of_match = self.current.as_ref().map(|m| (m.id.clone(), m.started));
            let play_started = self.play.as_ref().map(|play| play.started);
            match &of_match {
                Some((id, started)) => self.stop_and_save(Of::Match(id, *started)),
                None => self.stop_and_save(Of::Play(play_started.unwrap_or(wall))),
            }
            if let Some(current) = &mut self.current {
                current.entered = false;
                current.left = true;
            }
            return;
        }
        log::info!("starting a recording, by hand");
        // A match in progress is not recorded by itself from here on, so
        // its end does not stop this recording.
        if let Some(current) = &mut self.current {
            current.entered = false;
            current.left = true;
        }
        self.by_hand = Some(ByHand {
            began: (self.clock)(),
            since: wall,
            asked_at: now,
            restarts: 0,
        });
        self.begin_start(wall, now);
    }

    fn stop_by_hand(&mut self) {
        let Some(by_hand) = self.by_hand.take() else {
            return;
        };
        self.starting = false;
        self.stop_and_save(Of::ByHand(by_hand.began, by_hand.since));
    }

    /// True while the recording asked for or running was started by hand.
    pub fn is_by_hand(&self) -> bool {
        self.by_hand.is_some()
    }

    /// The pause key, or the tray's item: pauses the recording that runs,
    /// or lets a paused one go on.
    pub fn toggle_pause(&mut self, now: Duration) {
        let Some(progress) = &mut self.progress else {
            log::info!("nothing is recording, so there is nothing to pause");
            return;
        };
        if !self.recorder.capabilities().pause {
            log::info!("this recorder cannot pause a recording");
            return;
        }
        let pause = !self.recorder.is_paused();
        if !self.recorder.set_paused(pause) {
            log::warn!("the recording could not be paused or resumed");
            return;
        }
        if pause {
            progress.paused_at = Some(now);
            log::info!("the recording is paused");
        } else {
            if let Some(at) = progress.paused_at.take() {
                progress.paused_for += now.saturating_sub(at);
            }
            log::info!("the recording goes on");
        }
    }

    /// True while a recording is paused.
    pub fn is_paused(&self) -> bool {
        self.recording && self.recorder.is_paused()
    }

    /// The mark key: marks this moment in the recording that runs.
    pub fn mark(&mut self, now: Duration) {
        let Some(progress) = &mut self.progress else {
            log::info!("nothing is recording, so no moment was marked");
            return;
        };
        let at = progress.recorded(now);
        progress.marks.push(at);
        let seconds = at.as_secs();
        log::info!("marked the moment at {}:{:02}", seconds / 60, seconds % 60);
    }

    /// The recordings saved since the last call, each with its marks.
    pub fn take_saved(&mut self) -> Vec<Saved> {
        std::mem::take(&mut self.saved)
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
            self.stop_and_save(Of::Match(&current.id, current.started));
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
    use crate::recorder::testing::{Call, FakeRecorder};
    use crate::recording_name::testing::eighth_of_december;

    type TestSession = Session<FakeRecorder, FakeWindow>;

    fn config() -> SessionConfig {
        SessionConfig {
            focus_on_match_start: true,
            stop_delay: Duration::ZERO,
            automatic: true,
            zone: TimeZone::UTC,
        }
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

    fn clock() -> LocalTime {
        LocalTime {
            year: 2026,
            month: 12,
            day: 10,
            hour: 14,
            minute: 3,
            second: 22,
        }
    }

    const BY_HAND: &str = "Recording 2026-12-10 14.03.22.mp4";

    /// A session whose recorder can pause and whose clock stands still.
    fn by_hand_session(folder: &Path) -> TestSession {
        let mut recorder = FakeRecorder::new();
        recorder.capabilities.pause = true;
        let mut s = session_with(folder, recorder, config(), FakeWindow::in_front());
        s.clock = clock;
        s
    }

    /// Presses the record key and waits for the recording to run.
    fn record_by_hand(s: &mut TestSession, at: f64) {
        s.toggle_recording(secs(at), SystemTime::now());
        assert_eq!(s.phase(), Phase::Starting);
        s.tick(secs(at));
        s.tick(secs(at + 1.0));
        assert_eq!(s.phase(), Phase::Recording);
    }

    #[test]
    fn a_recording_is_started_and_stopped_by_hand_with_no_game_running() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        assert_eq!(s.phase(), Phase::Idle);

        record_by_hand(&mut s, 100.0);
        assert_eq!(calls(&s), [Call::Start]);
        assert!(s.recording_since().is_some(), "its file is not deleted");

        s.toggle_recording(secs(160.0), SystemTime::now());

        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert_eq!(s.phase(), Phase::Idle);
        assert!(dir.path().join(BY_HAND).exists());
    }

    #[test]
    fn a_recording_by_hand_is_named_after_the_game_that_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        s.on_game(&DEADLOCK);
        s.on_running(true);

        record_by_hand(&mut s, 100.0);
        s.toggle_recording(secs(160.0), SystemTime::now());

        assert_eq!(s.phase(), Phase::GameRunning);
        assert!(dir.path().join("Deadlock 2026-12-10 14.03.22.mp4").exists());
    }

    #[test]
    fn a_play_session_leaves_a_recording_started_by_hand_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        s.on_game(&DEADLOCK);
        s.on_running(true);
        record_by_hand(&mut s, 100.0);

        s.start_play_session(secs(110.0), SystemTime::now());
        assert!(s.in_play_session(), "so nothing starts when the hand stops");
        s.end_play_session();

        assert_eq!(calls(&s), [Call::Start]);
        assert_eq!(s.phase(), Phase::Recording);
        assert!(s.is_by_hand());
    }

    #[test]
    fn the_record_key_ends_a_play_sessions_recording_for_the_rest_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        s.on_game(&DEADLOCK);
        s.on_running(true);
        s.start_play_session(secs(100.0), SystemTime::now());
        s.tick(secs(100.0));
        s.tick(secs(101.0));
        assert_eq!(s.phase(), Phase::Recording);

        s.toggle_recording(secs(160.0), SystemTime::now());

        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert_eq!(s.phase(), Phase::GameRunning);
        assert!(s.in_play_session(), "so it is not recorded again");
        assert!(!s.is_by_hand());

        // The next press records by hand, and the session's end leaves it.
        record_by_hand(&mut s, 200.0);
        s.end_play_session();
        assert_eq!(calls(&s), [Call::Start, Call::Stop, Call::Start]);
        assert_eq!(s.phase(), Phase::Recording);
    }

    #[test]
    fn a_second_press_within_a_second_of_starting_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        let wall = SystemTime::now();

        s.toggle_recording(secs(100.0), wall);
        s.toggle_recording(secs(100.3), wall);
        s.toggle_recording(secs(100.9), wall);

        assert_eq!(calls(&s), [Call::Start], "the bounce stopped nothing");
        s.tick(secs(101.0));
        s.tick(secs(102.0));
        assert_eq!(s.phase(), Phase::Recording);

        s.toggle_recording(secs(102.5), wall);
        assert_eq!(calls(&s), [Call::Start, Call::Stop], "a real second press");
    }

    #[test]
    fn match_rules_do_not_cut_a_recording_started_by_hand() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        let wall = SystemTime::now();
        s.on_game(&DEADLOCK);
        s.on_running(true);
        record_by_hand(&mut s, 100.0);

        // A whole match, then the game closes.
        s.on_event(started("7"), secs(110.0), wall);
        s.on_event(map("start"), secs(111.0), wall);
        s.tick(secs(112.0));
        s.on_event(GameEvent::MatchEnded, secs(500.0), wall);
        s.tick(secs(501.0));
        s.on_running(false);
        s.on_running(false);
        s.tick(secs(600.0));

        assert_eq!(calls(&s), [Call::Start], "one recording, never stopped");
        assert_eq!(s.phase(), Phase::Recording);

        s.toggle_recording(secs(700.0), wall);
        assert!(dir.path().join(BY_HAND).exists());
        assert!(!dir.path().join("7.mp4").exists());
    }

    #[test]
    fn a_match_that_was_not_recorded_does_not_end_a_recording_started_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = FakeRecorder::new();
        recorder.starts = false;
        let mut s = session_with(dir.path(), recorder, config(), FakeWindow::in_front());
        s.clock = clock;
        let wall = SystemTime::now();
        s.on_running(true);
        s.on_event(started("7"), secs(100.0), wall);
        s.on_event(map("start"), secs(100.0), wall);
        s.tick(secs(100.0));
        assert_eq!(s.phase(), Phase::InMatch, "the match's start failed");

        s.recorder_mut().starts = true;
        record_by_hand(&mut s, 200.0);
        s.on_event(GameEvent::MatchEnded, secs(300.0), wall);
        s.tick(secs(301.0));

        assert_eq!(s.phase(), Phase::Recording);
        assert_eq!(s.recorder().stops(), 0);
    }

    #[test]
    fn the_record_key_stops_a_match_s_recording_for_the_rest_of_the_match() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        record(&mut s, "81");
        let wall = SystemTime::now();

        s.toggle_recording(secs(150.0), wall);

        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert!(dir.path().join("81.mp4").exists());
        assert_eq!(s.phase(), Phase::InMatch);

        // The map loading again does not start it over, and the match's end
        // has nothing to save.
        s.on_event(map("start"), secs(160.0), wall);
        s.on_event(GameEvent::MatchEnded, secs(170.0), wall);
        s.tick(secs(171.0));
        assert_eq!(calls(&s), [Call::Start, Call::Stop]);
        assert_eq!(s.phase(), Phase::GameRunning);
    }

    #[test]
    fn the_record_key_saves_at_once_a_recording_in_its_stop_delay() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        s.config.stop_delay = Duration::from_secs(10);
        record(&mut s, "82");
        s.on_event(GameEvent::MatchEnded, secs(102.0), SystemTime::now());
        assert_eq!(s.phase(), Phase::Finishing);

        s.toggle_recording(secs(103.0), SystemTime::now());

        assert!(dir.path().join("82.mp4").exists());
        assert_eq!(calls(&s), [Call::Start, Call::Stop], "and no new one");
    }

    #[test]
    fn a_paused_recording_is_resumed_and_stays_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        record_by_hand(&mut s, 100.0);

        s.toggle_pause(secs(110.0));
        assert!(s.is_paused());
        assert_eq!(s.phase(), Phase::Recording);
        s.tick(secs(111.0));
        s.toggle_pause(secs(120.0));
        assert!(!s.is_paused());
        s.toggle_recording(secs(130.0), SystemTime::now());

        assert_eq!(
            calls(&s),
            [Call::Start, Call::Pause, Call::Resume, Call::Stop]
        );
        assert_eq!(fs_names(dir.path()), [BY_HAND]);
    }

    #[test]
    fn a_paused_recording_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        record_by_hand(&mut s, 100.0);
        s.toggle_pause(secs(110.0));

        s.toggle_recording(secs(120.0), SystemTime::now());

        assert!(!s.is_paused());
        assert_eq!(fs_names(dir.path()), [BY_HAND]);
    }

    #[test]
    fn pausing_does_nothing_without_a_recording_or_a_recorder_that_can() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        s.toggle_pause(secs(10.0));
        assert!(!s.is_paused());

        let mut cannot = session(dir.path(), config());
        record(&mut cannot, "5");
        cannot.toggle_pause(secs(110.0));
        assert!(!cannot.is_paused());
        assert_eq!(calls(&cannot), [Call::Start]);
    }

    #[test]
    fn a_marked_moment_is_kept_with_the_recording_it_is_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        // The recording runs from 101 s on.
        record_by_hand(&mut s, 100.0);

        s.mark(secs(111.0));
        // Paused for 30 s: that time is not in the video.
        s.toggle_pause(secs(120.0));
        s.toggle_pause(secs(150.0));
        s.mark(secs(151.0));
        s.toggle_recording(secs(160.0), SystemTime::now());

        let [saved] = &s.take_saved()[..] else {
            panic!("expected one saved recording");
        };
        assert_eq!(saved.file, dir.path().join(BY_HAND));
        assert_eq!(saved.marks, [secs(10.0), secs(20.0)]);
        assert_eq!(s.take_saved(), [], "handed over once");
    }

    #[test]
    fn a_match_s_recording_can_be_marked_too_and_nothing_is_marked_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        s.mark(secs(50.0));
        record(&mut s, "9");

        s.mark(secs(131.0));
        s.on_event(GameEvent::MatchEnded, secs(200.0), SystemTime::now());

        let [saved] = &s.take_saved()[..] else {
            panic!("expected one saved recording");
        };
        assert_eq!(saved.file, dir.path().join("9.mp4"));
        assert_eq!(saved.marks, [secs(30.0)]);
    }

    #[test]
    fn a_recording_by_hand_that_ends_by_itself_is_saved_and_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        record_by_hand(&mut s, 100.0);

        s.recorder_mut().end_recording();
        s.tick(secs(200.0));

        assert!(dir.path().join(BY_HAND).exists(), "what was recorded");
        assert_eq!(calls(&s), [Call::Start, Call::Stop, Call::Start]);
        s.tick(secs(201.0));
        s.tick(secs(202.0));
        assert_eq!(s.phase(), Phase::Recording);
    }

    #[test]
    fn a_recording_by_hand_the_recorder_will_not_start_again_is_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        record_by_hand(&mut s, 100.0);

        // The disk is full: the recorder ends it and refuses a new one.
        s.recorder_mut().end_recording();
        s.recorder_mut().starts = false;
        s.tick(secs(200.0));
        s.tick(secs(201.0));

        assert_eq!(s.phase(), Phase::Idle);
        assert!(dir.path().join(BY_HAND).exists());
        // The record key starts a new one; it does not "stop" the old.
        s.recorder_mut().starts = true;
        record_by_hand(&mut s, 300.0);
    }

    #[test]
    fn quitting_saves_a_recording_started_by_hand() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = by_hand_session(dir.path());
        record_by_hand(&mut s, 100.0);

        s.end_now();

        assert!(dir.path().join(BY_HAND).exists());
        assert_eq!(s.phase(), Phase::Idle);
    }

    fn fs_names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    // The recordings folder as the library's root (#38).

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
            [Saved {
                file: saved,
                marks: Vec::new(),
                game: Some("Deadlock".into()),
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
        assert_eq!(handed[0].file, saved);
        assert_eq!(handed[0].game.as_deref(), Some("Hollow: Mole"));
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
    fn a_match_recording_stopped_by_hand_is_still_named_for_its_match() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_with_game_folders(dir.path());
        record_on_the_eighth(&mut s, "44");

        s.toggle_recording(secs(500.0), SystemTime::now());

        let folder = dir.path().join("Deadlock");
        assert!(
            folder
                .join("Deadlock 2026-12-08 19-03-00 match 44.mp4")
                .exists()
        );
    }

    #[test]
    fn a_recording_by_hand_goes_in_the_folder_of_the_game_that_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_with_game_folders(dir.path());
        s.on_running(true);
        s.toggle_recording(secs(100.0), eighth_of_december());
        s.tick(secs(100.0));
        s.tick(secs(101.0));

        s.toggle_recording(secs(160.0), SystemTime::now());

        let saved = dir
            .path()
            .join("Deadlock")
            .join("Deadlock 2026-12-08 19-03-00.mp4");
        assert!(saved.exists());
        let handed = s.take_saved();
        assert_eq!(handed[0].file, saved);
        assert_eq!(handed[0].game.as_deref(), Some("Deadlock"));
        assert_eq!(handed[0].started, eighth_of_december());
    }

    #[test]
    fn a_recording_by_hand_with_no_game_running_goes_in_the_desktop_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_with_game_folders(dir.path());
        s.toggle_recording(secs(100.0), eighth_of_december());
        s.tick(secs(100.0));
        s.tick(secs(101.0));

        s.toggle_recording(secs(160.0), SystemTime::now());

        let saved = dir
            .path()
            .join("Desktop")
            .join("Desktop 2026-12-08 19-03-00.mp4");
        assert!(saved.exists());
        assert_eq!(s.take_saved()[0].game, None);
    }

    #[test]
    fn a_recording_in_shadowplays_folder_is_still_named_after_its_match_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session(dir.path(), config());
        record_on_the_eighth(&mut s, "81038409");

        s.on_event(GameEvent::MatchEnded, secs(102.0), SystemTime::now());

        let saved = dir.path().join("81038409.mp4");
        assert!(saved.exists());
        assert_eq!(s.take_saved()[0].file, saved);
    }
}
