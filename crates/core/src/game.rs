//! Which games the app knows, and which of them is running.
//!
//! A [`GameIdentity`] is what tells one game from another: its name, its
//! process and its Steam app id. It says nothing about matches. A
//! [`KnownGame`] pairs an identity with the game's detector, if it has one
//! (see `detector`). [`KNOWN_GAMES`] is the list the engine looks through.

use crate::detector::{Detector, deadlock};

/// What identifies a game.
#[derive(Debug, PartialEq, Eq)]
pub struct GameIdentity {
    pub name: &'static str,
    /// Executable name, compared case-insensitively.
    pub process: &'static str,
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
    name: "Deadlock",
    process: "deadlock.exe",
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
        .position(|game| is_process_running(game.identity.process))
}

/// The known games' names in words, for "Waiting for …".
pub fn names(known: &[KnownGame]) -> String {
    let names: Vec<_> = known.iter().map(|game| game.identity.name).collect();
    names.join(" or ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: KnownGame = KnownGame {
        identity: GameIdentity {
            name: "Plain",
            process: "plain.exe",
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
        assert_eq!(names(KNOWN_GAMES), "Deadlock");
    }
}
