//! The messages the app and the recorder process exchange. Both sides use
//! these types, so neither can drift from the other.
//!
//! A message is one JSON object on one line. The app writes [`Command`]s to
//! the recorder process's standard input and reads [`Event`]s from its
//! standard output; the process's standard error carries its log.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::game::GameIdentity;

/// What the app asks of the recorder process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Record the main screen into `file`, which must not exist yet.
    /// Answered by [`Event::Started`] or [`Event::StartFailed`].
    Start { file: PathBuf, video: VideoSettings },
    /// Stop the recording and finish its file. Answered by
    /// [`Event::Stopped`] or [`Event::StopFailed`].
    Stop,
    /// The game to capture from now on, or none. While its window is in
    /// front the recorder process captures the game itself; otherwise, and
    /// whenever that cannot work, it captures the screen. It watches the
    /// window in front by itself. Not answered; each change of capture is
    /// told with [`Event::Capture`].
    Follow { game: Option<FollowedGame> },
    /// Say how far the recording has got. Answered by [`Event::Progress`],
    /// recording or not, so it also shows the process still answers.
    Progress,
    /// Stop whatever records, then exit.
    Shutdown,

    // Recovery (#84).
    /// Build the capture again: stop what records, finishing its file, then
    /// let go of every encoder and writer so the next recording gets new
    /// ones. A recording that was stopped for it is answered by
    /// [`Event::Stopped`] or [`Event::StopFailed`] first; the rebuild itself
    /// by [`Event::Rebuilt`] or [`Event::RebuildFailed`].
    Rebuild,

    /// The chosen apps: the apps to record instead of the full screen, by
    /// executable name, at most [`MOST_APPS`]. None means the full screen.
    /// The recorder process watches which of them is open and in front by
    /// itself. Not answered; each change of capture is told with
    /// [`Event::Capture`].
    Apps { apps: Vec<String> },
    // Hotkeys (#80).
    /// Pause the recording, or let it go on, in the same file. Answered by
    /// [`Event::Paused`] or [`Event::PauseFailed`].
    Pause { paused: bool },

    // Instant replay (#81).
    /// Keep the last minutes of encoded video and sound in memory from now
    /// on, or with `None` stop keeping them and drop what was kept. A new
    /// `keep` while one is kept starts afresh. Answered by
    /// [`Event::ReplayStarted`] or [`Event::ReplayEnded`]. A recording
    /// started meanwhile shares the encode, and the other way round.
    Replay { keep: Option<ReplayKeep> },
    /// Write what instant replay holds into `file`, which must not exist
    /// yet and must end in `.mp4`, without encoding it again: all of it, or
    /// with `quick` what the shorter save keeps. Answered, once the file is
    /// whole, by [`Event::ReplaySaved`], or by [`Event::ReplaySaveFailed`].
    SaveReplay { file: PathBuf, quick: bool },
}

/// What instant replay is to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayKeep {
    /// What a save holds.
    pub full: Kept,
    /// What the shorter save holds; `None` keeps none.
    pub quick: Option<Kept>,
    /// The picture to encode, unless a recording is running: then its
    /// encode is the one shared.
    pub video: VideoSettings,
}

/// How much of the past is kept for one kind of save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub seconds: u32,
    /// The most memory those seconds may take, in megabytes. With less,
    /// fewer seconds are kept.
    pub megabytes: u32,
}

/// How many apps can be chosen to record instead of the full screen.
pub const MOST_APPS: usize = 5;

/// The game the recorder process is to capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedGame {
    /// Executable name, compared case-insensitively.
    pub process: String,
    /// False for an app that only might be a game. It gets one attempt at
    /// the game capture instead of three.
    pub sure: bool,
}

impl FollowedGame {
    /// A known or recognised game: both are surely games.
    pub fn of(game: &GameIdentity) -> Self {
        Self {
            process: game.process.to_string(),
            sure: true,
        }
    }
}

/// What the recorder process tells the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The engine is up and commands will be answered. Sent once, first.
    Ready {
        engine: EngineKind,
        version: String,
        /// The engine's names for the video encoders it found on this PC,
        /// in the order a recording tries them. Empty when it found none,
        /// and then nothing can be recorded.
        #[serde(default)]
        encoders: Vec<String>,
    },
    /// The engine could not start. The process exits after sending this.
    EngineFailed {
        reason: String,
    },
    /// Recording began.
    Started {
        file: PathBuf,
        /// The engine's own name for the video encoder in use.
        encoder: String,
        /// False when the processor encodes, the fallback.
        hardware: bool,
    },
    StartFailed {
        reason: String,
    },
    /// The recording ended and `file` is complete.
    Stopped {
        file: PathBuf,
    },
    StopFailed {
        reason: String,
    },
    /// How far the recording has got. `frames` is how many encoded pictures
    /// went into the file so far: `Some(0)` while nothing records, `None`
    /// when the engine cannot tell.
    Progress {
        frames: Option<u64>,
    },
    /// What gives the picture changed, or why it did not. Sent whenever
    /// either changes, recording or not.
    Capture {
        capture: Capture,
        /// A sentence for the activity, such as "the game cannot be opened".
        reason: String,
        /// The screen is recorded because the game capture was given up
        /// for this game, which is worth a notice (#84). Left out of the
        /// message when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        gave_up: bool,
    },

    // Recovery (#84).
    /// The capture was built again and the next start gets new encoders.
    Rebuilt,
    /// The capture could not be built again. The process goes on as it
    /// was; the app replaces it.
    RebuildFailed {
        reason: String,
    },
    /// The engine lost its graphics device: the driver was restarted or
    /// replaced, or the card went away. Said once per loss, at any moment.
    /// The app replaces the process once the driver has had time to settle.
    DeviceLost,

    // Hotkeys (#80).
    /// The recording is paused now, or goes on.
    Paused {
        paused: bool,
    },
    /// The recording could not be paused or resumed; it is as it was.
    PauseFailed {
        reason: String,
    },

    // Instant replay (#81).
    /// Instant replay keeps from now on.
    ReplayStarted,
    /// Instant replay keeps nothing any more: it was told to stop, could
    /// not start, or was dropped for a rebuild. `reason` says which.
    ReplayEnded {
        reason: String,
    },
    /// Sent after [`Event::Progress`] while instant replay is kept: how
    /// many encoded pictures it took so far, `None` when the engine cannot
    /// tell.
    ReplayProgress {
        frames: Option<u64>,
    },
    /// The clip is whole, at `file`.
    ReplaySaved {
        file: PathBuf,
    },
    ReplaySaveFailed {
        reason: String,
    },
}

/// What gives the recording its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capture {
    /// OBS's game capture, from inside the game.
    Game,
    /// The main screen.
    Screen,

    /// The window of a chosen app.
    App,
}

/// Which engine a recorder process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    /// OBS's engine, the real one.
    Obs,
    /// Answers every command and records nothing. It is what runs on macOS
    /// and in tests.
    StandIn,
}

/// The picture a recording is asked for. The codec is H.264 and the size is
/// the screen's; neither is a choice yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSettings {
    pub frames_per_second: u32,
    /// The target bitrate, in kilobits a second.
    pub bitrate_kbps: u32,
}

impl Default for VideoSettings {
    /// What the owner's comparison with ShadowPlay used on 2026-12-10.
    fn default() -> Self {
        Self {
            frames_per_second: 60,
            bitrate_kbps: 16_000,
        }
    }
}

/// A message as the line that carries it, newline included.
pub fn encode<T: Serialize>(message: &T) -> String {
    let mut line = serde_json::to_string(message).expect("a message is always valid JSON");
    line.push('\n');
    line
}

/// The message on `line`, or `None` if the line is not one: a library that
/// printed to the wrong stream must not break the exchange.
pub fn decode<T: DeserializeOwned>(line: &str) -> Option<T> {
    serde_json::from_str(line.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_one_line_of_json_that_names_itself() {
        let start = Command::Start {
            file: PathBuf::from("C:/Videos/test.mp4"),
            video: VideoSettings::default(),
        };

        assert_eq!(
            encode(&start),
            "{\"command\":\"start\",\"file\":\"C:/Videos/test.mp4\",\
             \"video\":{\"frames_per_second\":60,\"bitrate_kbps\":16000}}\n"
        );
        assert_eq!(encode(&Command::Stop), "{\"command\":\"stop\"}\n");
    }

    #[test]
    fn following_a_game_names_its_process() {
        let follow = Command::Follow {
            game: Some(FollowedGame::of(&crate::game::DEADLOCK)),
        };

        assert_eq!(
            encode(&follow),
            "{\"command\":\"follow\",\"game\":{\"process\":\"deadlock.exe\",\"sure\":true}}\n"
        );
        assert_eq!(decode::<Command>(&encode(&follow)), Some(follow));
        assert_eq!(
            decode::<Command>("{\"command\":\"follow\",\"game\":null}"),
            Some(Command::Follow { game: None })
        );
    }

    #[test]
    fn a_change_of_capture_is_an_event() {
        let event = Event::Capture {
            capture: Capture::Screen,
            reason: "the game cannot be opened".into(),
            gave_up: false,
        };
        let gave_up =
            "{\"event\":\"capture\",\"capture\":\"screen\",\"reason\":\"black\",\"gave_up\":true}";
        assert_eq!(
            decode::<Event>(gave_up),
            Some(Event::Capture {
                capture: Capture::Screen,
                reason: "black".into(),
                gave_up: true,
            })
        );

        assert_eq!(
            encode(&event),
            "{\"event\":\"capture\",\"capture\":\"screen\",\"reason\":\"the game cannot be opened\"}\n"
        );
    }

    #[test]
    fn the_chosen_apps_are_named_by_their_exes() {
        let apps = Command::Apps {
            apps: vec!["notepad.exe".into(), "Code.exe".into()],
        };

        assert_eq!(
            encode(&apps),
            "{\"command\":\"apps\",\"apps\":[\"notepad.exe\",\"Code.exe\"]}\n"
        );
        assert_eq!(decode::<Command>(&encode(&apps)), Some(apps));
        assert_eq!(
            encode(&Event::Capture {
                capture: Capture::App,
                reason: "the chosen app in front is recorded".into(),
                gave_up: false,
            }),
            "{\"event\":\"capture\",\"capture\":\"app\",\
             \"reason\":\"the chosen app in front is recorded\"}\n"
        );
    }

    #[test]
    fn an_event_survives_the_trip() {
        let started = Event::Started {
            file: PathBuf::from("a b/é.mp4"),
            encoder: "obs_nvenc_h264_tex".into(),
            hardware: true,
        };

        assert_eq!(decode::<Event>(&encode(&started)), Some(started));
    }

    #[test]
    fn a_ready_from_before_encoders_were_listed_names_none() {
        let ready =
            decode::<Event>("{\"event\":\"ready\",\"engine\":\"obs\",\"version\":\"32.1.0\"}");

        assert_eq!(
            ready,
            Some(Event::Ready {
                engine: EngineKind::Obs,
                version: "32.1.0".into(),
                encoders: Vec::new(),
            })
        );
    }

    #[test]
    fn progress_is_asked_for_and_answered_in_frames() {
        assert_eq!(encode(&Command::Progress), "{\"command\":\"progress\"}\n");
        assert_eq!(
            encode(&Event::Progress { frames: Some(120) }),
            "{\"event\":\"progress\",\"frames\":120}\n"
        );
    }

    #[test]
    fn the_recovery_messages_name_themselves() {
        assert_eq!(encode(&Command::Rebuild), "{\"command\":\"rebuild\"}\n");
        assert_eq!(encode(&Event::Rebuilt), "{\"event\":\"rebuilt\"}\n");
        assert_eq!(encode(&Event::DeviceLost), "{\"event\":\"device_lost\"}\n");
        assert_eq!(
            decode::<Event>("{\"event\":\"rebuild_failed\",\"reason\":\"busy\"}"),
            Some(Event::RebuildFailed {
                reason: "busy".into()
            })
        );
    }

    #[test]
    fn a_line_that_is_no_message_is_skipped() {
        assert_eq!(decode::<Event>("info: loaded module win-capture\r\n"), None);
        assert_eq!(decode::<Event>("{\"event\":\"unheard_of\"}"), None);
    }

    #[test]
    fn the_defaults_are_the_comparison_s() {
        let video = VideoSettings::default();

        assert_eq!(video.frames_per_second, 60);
        assert_eq!(video.bitrate_kbps, 16_000);
    }
    #[test]
    fn instant_replay_is_asked_for_by_its_lengths_and_its_memory() {
        let keep = Command::Replay {
            keep: Some(ReplayKeep {
                full: Kept {
                    seconds: 300,
                    megabytes: 823,
                },
                quick: None,
                video: VideoSettings::default(),
            }),
        };

        assert_eq!(
            encode(&keep),
            "{\"command\":\"replay\",\"keep\":{\"full\":{\"seconds\":300,\"megabytes\":823},\
             \"quick\":null,\
             \"video\":{\"frames_per_second\":60,\"bitrate_kbps\":16000}}}\n"
        );
        assert_eq!(decode::<Command>(&encode(&keep)), Some(keep));
        assert_eq!(
            encode(&Command::Replay { keep: None }),
            "{\"command\":\"replay\",\"keep\":null}\n"
        );
    }

    #[test]
    fn a_save_of_instant_replay_names_its_file_and_is_answered_with_it() {
        assert_eq!(
            encode(&Command::SaveReplay {
                file: "C:/Videos/.clip.mp4".into(),
                quick: true,
            }),
            "{\"command\":\"save_replay\",\"file\":\"C:/Videos/.clip.mp4\",\"quick\":true}\n"
        );
        assert_eq!(
            encode(&Event::ReplaySaved {
                file: "C:/Videos/.clip.mp4".into()
            }),
            "{\"event\":\"replay_saved\",\"file\":\"C:/Videos/.clip.mp4\"}\n"
        );
        assert_eq!(
            decode::<Event>("{\"event\":\"replay_progress\",\"frames\":90}"),
            Some(Event::ReplayProgress { frames: Some(90) })
        );
    }

    #[test]
    fn a_pause_says_which_way_and_is_answered_the_same_way() {
        assert_eq!(
            encode(&Command::Pause { paused: true }),
            "{\"command\":\"pause\",\"paused\":true}\n"
        );
        assert_eq!(
            encode(&Event::Paused { paused: false }),
            "{\"event\":\"paused\",\"paused\":false}\n"
        );
    }
}
