//! Detectors: each turns one game's own signals into match events.
//!
//! A game may have a detector or not (see `game::KnownGame`). The engine
//! polls the running game's detector once a step and hands its
//! [`GameEvent`]s to the match session, which knows nothing about any game.
//! Supporting matches in another game means adding a module here and a line
//! in `game::KNOWN_GAMES`, and nothing else.

use std::path::PathBuf;
use std::time::Duration;

use crate::game::GameIdentity;
use crate::settings::Settings;

pub mod deadlock;

/// Something a game's signals said about a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameEvent {
    MatchStarted {
        match_id: String,
    },
    MapLoaded {
        map: String,
        /// The map means a real match. Only the detector knows the game's
        /// maps, so it decides.
        recordable: bool,
    },
    MatchEnded,
}

/// What a detector may read besides the game's own files.
pub struct Signals<'a> {
    /// The running game.
    pub game: &'a GameIdentity,
    pub settings: &'a Settings,
    /// Where Steam is installed. Asked for only when needed.
    pub steam_root: &'a dyn Fn() -> Option<PathBuf>,
}

pub trait Detector {
    /// The match events since the last poll, oldest first. Called about once
    /// a second while the game runs. `now` is a monotonic time.
    fn poll(&mut self, signals: &Signals<'_>, now: Duration) -> Vec<GameEvent>;

    /// The game has closed. Whatever was being followed is found again at
    /// the next poll: the game may be reinstalled elsewhere before its next
    /// run.
    fn game_closed(&mut self);
}
