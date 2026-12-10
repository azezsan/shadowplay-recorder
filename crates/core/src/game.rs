//! Which games the app knows, and which of them is running.
//!
//! A [`GameIdentity`] is what tells one game from another: its name, its
//! process and its Steam app id. It says nothing about matches. A
//! [`KnownGame`] pairs an identity with the game's detector, if it has one
//! (see `detector`). [`KNOWN_GAMES`] is the list the engine looks through
//! first; any other game is recognised by its signs (see `recognise`).

use std::borrow::Cow;

use crate::detector::{Detector, deadlock};

/// What identifies a game.
/// A known game's is written in the code; a recognised game's is worked out
/// while the app runs (see `recognise`), so the words are owned or borrowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameIdentity {
    pub name: Cow<'static, str>,
    /// Executable name, compared case-insensitively.
    pub process: Cow<'static, str>,
    /// `None` for a game that is not on Steam.
    pub steam_app_id: Option<&'static str>,
}

/// A game the app looks for.
pub struct KnownGame {
    pub identity: GameIdentity,
    /// Makes the game's detector. `None` for a game without one: it has no
    /// match events, so no match of it is ever recorded.
    pub detector: Option<fn() -> Box<dyn Detector>>,
}

pub const DEADLOCK: GameIdentity = GameIdentity {
    name: Cow::Borrowed("Deadlock"),
    process: Cow::Borrowed("deadlock.exe"),
    steam_app_id: Some("1422450"),
};

/// Every game the app looks for. When several run at once, the earliest
/// listed is the one followed.
pub static KNOWN_GAMES: &[KnownGame] = &[KnownGame {
    identity: DEADLOCK,
    detector: Some(deadlock::detector),
}];

/// The position in `known` of the first game whose process is running.
pub fn running(known: &[KnownGame], is_process_running: impl Fn(&str) -> bool) -> Option<usize> {
    known
        .iter()
        .position(|game| is_process_running(&game.identity.process))
}

/// What stands for the game's name while none runs: "Waiting for …".
pub const ANY_GAME: &str = "a game";

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: KnownGame = KnownGame {
        identity: GameIdentity {
            name: Cow::Borrowed("Plain"),
            process: Cow::Borrowed("plain.exe"),
            steam_app_id: None,
        },
        detector: None,
    };

    #[test]
    fn finds_the_known_game_that_is_running() {
        let known = [
            KnownGame {
                identity: DEADLOCK,
                detector: None,
            },
            PLAIN,
        ];
        assert_eq!(running(&known, |_| false), None);
        assert_eq!(running(&known, |process| process == "plain.exe"), Some(1));
        assert_eq!(running(&known, |_| true), Some(0), "the earliest listed");
    }

    #[test]
    fn deadlock_is_known_and_has_a_detector() {
        let deadlock = &KNOWN_GAMES[0];
        assert_eq!(deadlock.identity, DEADLOCK);
        assert!(deadlock.detector.is_some());
    }
}
