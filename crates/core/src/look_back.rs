//! Look back (#89): the rules of the window a player opens over the game
//! to see what was just recorded, while the recording goes on.
//!
//! - [`source`] says what the window shows: the recording in progress, what
//!   instant replay holds, or nothing.
//! - [`News`] is what the engine tells the window to do, and [`Shown`]
//!   what it shows.
//! - [`opens_at`] is where the window starts playing: a little behind
//!   live, because a recording can only be read up to the last piece the
//!   recorder has finished.
//! - [`key_request`] is the window's key table: the player's keys for
//!   play, pause and one-picture steps, and Esc to close.
//!
//! The engine carries the rules out (`engine/look_back.rs`); the window is
//! the app's (`crates/app/src/look_back/`). Nothing here touches a file or
//! a window.

use std::path::PathBuf;
use std::time::Duration;

use crate::playback;

/// How far behind live the window opens. The recorder finishes a piece of
/// the recording about every second, and only whole pieces can be read.
pub const BEHIND_LIVE: Duration = Duration::from_secs(2);

/// Playback this close to the end of what is written counts as live.
pub const LIVE_WITHIN: Duration = Duration::from_secs(4);

/// What the window says when neither a recording runs nor instant replay
/// keeps anything.
pub const NOTHING_KEPT: &str =
    "Nothing is being kept. Start a recording or switch instant replay on to look back.";

/// What the player is told when the game in front fills the screen in a
/// way no other window can show over.
pub const NEEDS_BORDERLESS: &str = "Look-back cannot show over a game in exclusive full screen. \
     Set the game to borderless or windowed full screen.";

/// What the window says while a recording that was looked at has stopped.
pub const RECORDING_ENDED: &str = "The recording has ended. It is in the library.";

/// What the window says while what instant replay holds is fetched.
pub const FETCHING: &str = "Fetching what instant replay holds…";

/// What the window says while a recording has no first piece to read yet.
pub const WAITING: &str = "Waiting for the recording's first second…";

/// Where what the window shows comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The recording in progress, read while it is written.
    Recording,
    /// What instant replay holds at this moment.
    InstantReplay,
    /// Nothing is being kept.
    Nothing,
}

/// What the window shows: a recording that runs comes first, then instant
/// replay if it is switched on, and otherwise nothing.
pub fn source(recording: bool, instant_replay: bool) -> Source {
    match (recording, instant_replay) {
        (true, _) => Source::Recording,
        (false, true) => Source::InstantReplay,
        (false, false) => Source::Nothing,
    }
}

/// What the look-back window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// The recording in progress at `file`, which is still being written.
    Recording {
        file: PathBuf,
        /// Whether its sound may be played: not while the app's own
        /// sounds are being recorded.
        heard: bool,
    },
    /// What instant replay holds is on its way; say so meanwhile.
    Fetching,
    /// What instant replay held, whole, at `file`.
    InstantReplay { file: PathBuf, heard: bool },
    /// No video, and why, as a sentence.
    Nothing { why: String },
}

/// What the engine tells the app about the look-back window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// Open the window showing this, or show this in the open window.
    Show(Shown),
    /// Close the window and hand keyboard and mouse back to the game.
    Close,
    /// The window cannot show over the game: tell the player why.
    CannotShow { why: String },
}

/// Where in a recording of which `written` is readable the window starts
/// playing.
pub fn opens_at(written: Duration) -> Duration {
    written.saturating_sub(BEHIND_LIVE)
}

/// How far before its end what instant replay held starts playing.
pub const REPLAY_OPENS_BEFORE_END: Duration = Duration::from_secs(15);

/// Where what instant replay held, `length` long, starts playing: near its
/// end, where the moment that was just played is.
pub fn replay_opens_at(length: Duration) -> Duration {
    length.saturating_sub(REPLAY_OPENS_BEFORE_END)
}

/// Whether playback at `position` is live: as close to the end of what is
/// written as the window gets.
pub fn is_live(position: Duration, written: Duration) -> bool {
    written.saturating_sub(position) <= LIVE_WITHIN
}

/// Something asked of the look-back window by a key or a click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// One of the player's own requests, carried out as the player does.
    Play(playback::Request),
    /// Back to live: the end of what is written, less [`BEHIND_LIVE`].
    Live,
    /// Close the window.
    Close,
}

/// What a key asks of the look-back window. `key` and `control` are as
/// for [`playback::key_request`], whose keys these are: play and pause,
/// the jumps, the one-picture steps, the tenths and the volume. End goes
/// to live and Esc closes. The player's keys that act on a library item
/// (keep, share, edit, recycle, previous and next) and full screen do
/// nothing here: a recording in progress is no library item yet.
pub fn key_request(key: &str, control: bool) -> Option<Request> {
    use playback::Request::*;
    match playback::key_request(key, control)? {
        Leave => Some(Request::Close),
        ToEnd => Some(Request::Live),
        request @ (PlayOrPause | Back(_) | Forward(_) | PictureBack | PictureForward
        | ToTenth(_) | Louder | Quieter | MuteOrUnmute) => Some(Request::Play(request)),
        FullScreenOrWindow | Previous | Next | Edit | Share | Recycle | KeepOrNot | Readout => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::{LONG_JUMP, SHORT_JUMP};

    #[test]
    fn a_recording_comes_before_instant_replay_and_neither_is_nothing() {
        assert_eq!(source(true, true), Source::Recording);
        assert_eq!(source(true, false), Source::Recording);
        assert_eq!(source(false, true), Source::InstantReplay);
        assert_eq!(source(false, false), Source::Nothing);
    }

    #[test]
    fn the_window_opens_two_seconds_behind_live() {
        let cases = [(0, 0), (1, 0), (2, 0), (3, 1), (65, 63), (3600, 3598)];
        for (written, opens) in cases {
            assert_eq!(
                opens_at(Duration::from_secs(written)),
                Duration::from_secs(opens),
                "{written} s written"
            );
        }
    }

    #[test]
    fn what_instant_replay_held_opens_fifteen_seconds_before_its_end() {
        let cases = [(0, 0), (10, 0), (15, 0), (30, 15), (300, 285)];
        for (length, opens) in cases {
            assert_eq!(
                replay_opens_at(Duration::from_secs(length)),
                Duration::from_secs(opens),
                "{length} s held"
            );
        }
    }

    #[test]
    fn playback_near_the_end_of_what_is_written_is_live() {
        let written = Duration::from_secs(100);
        let cases = [
            (98, true),
            (96, true),
            (95, false),
            (10, false),
            (100, true),
        ];
        for (position, live) in cases {
            assert_eq!(
                is_live(Duration::from_secs(position), written),
                live,
                "at {position} s"
            );
        }
    }

    #[test]
    fn the_window_has_the_player_s_keys_for_play_pause_and_steps() {
        use playback::Request as P;
        let cases = [
            ("space", Some(Request::Play(P::PlayOrPause))),
            ("k", Some(Request::Play(P::PlayOrPause))),
            (",", Some(Request::Play(P::PictureBack))),
            (".", Some(Request::Play(P::PictureForward))),
            ("left", Some(Request::Play(P::Back(SHORT_JUMP)))),
            ("right", Some(Request::Play(P::Forward(SHORT_JUMP)))),
            ("j", Some(Request::Play(P::Back(LONG_JUMP)))),
            ("l", Some(Request::Play(P::Forward(LONG_JUMP)))),
            ("home", Some(Request::Play(P::ToTenth(0)))),
            ("5", Some(Request::Play(P::ToTenth(5)))),
            ("up", Some(Request::Play(P::Louder))),
            ("down", Some(Request::Play(P::Quieter))),
            ("m", Some(Request::Play(P::MuteOrUnmute))),
            ("end", Some(Request::Live)),
            ("escape", Some(Request::Close)),
            // The player's keys that have no meaning over a game.
            ("f", None),
            ("delete", None),
            ("s", None),
            ("e", None),
            ("pageup", None),
            ("pagedown", None),
            ("i", None),
            ("q", None),
        ];
        for (key, expected) in cases {
            assert_eq!(key_request(key, false), expected, "{key}");
        }
        assert_eq!(key_request("d", true), None, "Ctrl+D keeps a library item");
    }
}
