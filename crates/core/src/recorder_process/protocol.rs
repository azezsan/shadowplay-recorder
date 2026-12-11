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
use crate::sound::SoundSettings;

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

    /// The sound rows to record from now on, and the game whose sound the
    /// Game row records, by its executable name. Not answered. Levels and
    /// mutes take effect at once, in a recording that is running too; the
    /// number of sound tracks and their names are set when one starts.
    Sound {
        sound: SoundSettings,
        game: Option<String>,
    },

    // Screenshots (#83).
    /// Save a still of the picture as it is now into `file`, a PNG that
    /// must not exist yet, at the size of whichever capture gives the
    /// picture. It works while nothing records too, and changes nothing
    /// about what is captured. Answered by [`Event::Screenshot`] or
    /// [`Event::ScreenshotFailed`].
    Screenshot { file: PathBuf },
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

    // Look back (#89).
    /// Say whether the app's own sounds are being recorded just now, so
    /// the look-back window knows whether it may play sound. Answered by
    /// [`Event::AppSound`].
    AppSound,

    // Instant replay on disk (#82).
    /// Seal everything instant replay took so far into its ring file, so
    /// that the app can read a clip out of it. Only for instant replay
    /// kept in a ring. Answered by [`Event::ReplaySealed`] or
    /// [`Event::ReplayRingFailed`].
    SealReplay,
}

/// What instant replay is to keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayKeep {
    /// What a save holds.
    pub full: Kept,
    /// What the shorter save holds; `None` keeps none.
    pub quick: Option<Kept>,
    /// The picture to encode, unless a recording is running: then its
    /// encode is the one shared.
    pub video: VideoSettings,

    // Instant replay on disk (#82).
    /// The ring file to keep it in, in place of memory. `quick` is not
    /// kept then: the shorter save is read from the same ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring: Option<RingAsk>,
}

/// The ring file instant replay is to be kept in. The recorder process
/// makes it, with a key of its own wrapped for the Windows account in the
/// key file beside it (`recorder_core::replay_ring`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingAsk {
    /// A file that does not exist yet.
    pub file: PathBuf,
    /// The ring's whole size, in megabytes.
    pub megabytes: u32,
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
        /// The recording is HDR10 (#88). Left out of the message when
        /// false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hdr: bool,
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

    // Quality and encoders (#78).
    /// An encoder a start tried would not start, whatever it was asked for.
    /// Sent before the start's own answer, once per encoder that failed.
    EncoderFailed {
        encoder: String,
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
    // Instant replay on disk (#82).
    /// Everything instant replay took before the [`Command::SealReplay`]
    /// is in its ring file.
    ReplaySealed,
    /// The ring file could not be made or written, or writing it fell too
    /// far behind. Instant replay keeps nothing any more and its ring file
    /// is gone; the app asks for it again in memory. Said in place of
    /// [`Event::ReplayStarted`] or [`Event::ReplaySealed`], or at any
    /// moment while a ring is kept.
    ReplayRingFailed {
        reason: String,
    },

    // Screenshots (#83).
    /// The screenshot is in `file`, whole.
    Screenshot {
        file: PathBuf,
        /// The app's own sounds are being recorded just now, so a shutter
        /// sound would be in the recording. Left out of the message when
        /// false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        silent: bool,
    },
    /// No screenshot came of it, and nothing is left at `file`.
    ScreenshotFailed {
        file: PathBuf,
        reason: String,
    },

    // Recording lighter (#85).
    /// The engine's frame counters, sent after [`Event::Progress`] while a
    /// recording runs, by an engine that keeps them.
    FrameCounts {
        counts: FrameCounts,
    },

    // Look back (#89).
    /// Whether the app's own sounds are being recorded just now: they are
    /// while all PC sound stands in for the apps' own captures.
    AppSound {
        recorded: bool,
    },
}

/// The engine's frame counters. Each only grows, until the engine sets its
/// video up again and they start from nothing. What matters is how much
/// they grew between two readings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameCounts {
    /// The pictures the engine was due to draw.
    pub rendered: u64,
    /// Those of them it did not draw in time: the graphics card was busy.
    pub lagged: u64,
    /// The pictures the encoder was due to take.
    pub encoded: u64,
    /// Those of them it did not take: the encoder was busy.
    pub skipped: u64,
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

/// How a recording is to be made: the ways to try, first to last. The first
/// that starts is the one used. The app plans them (`crate::encoders::plan`);
/// with none listed the engine plans for the default quality itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSettings {
    #[serde(default)]
    pub attempts: Vec<Attempt>,

    // Recording lighter (#85).
    /// Each encoder is asked to work less for a picture than it usually
    /// is, because the game makes recording fall behind. Left out of the
    /// message when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lighter: bool,
}

/// One way to make a recording: an encoder and what it is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    /// The engine's name for the video encoder.
    pub encoder: String,
    /// The picture's height in pixels. The engine keeps the screen's shape
    /// and never goes above the screen's own height.
    pub height: u32,
    pub frames_per_second: u32,
    /// The quality the encoder aims for, on AV1's scale of 0 to 63. Lower
    /// is sharper and bigger. The engine brings it onto the encoder's own
    /// scale.
    pub quality: u8,
    /// The bitrate the encoder never goes over, in kilobits a second.
    pub top_kbps: u32,
    /// How many B-frames in a row the encoder may use.
    pub b_frames: u8,

    // HDR recordings (#88).
    /// Record HDR10: ten bits, BT.2020 colours, the PQ brightness curve.
    /// Left out of the message when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hdr: bool,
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
             \"video\":{\"attempts\":[]}}\n"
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
            hdr: false,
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
    fn a_start_lists_the_ways_to_try_in_order() {
        let start = Command::Start {
            file: PathBuf::from("a.mp4"),
            video: VideoSettings {
                attempts: vec![Attempt {
                    encoder: "obs_nvenc_h264_tex".into(),
                    height: 1080,
                    frames_per_second: 60,
                    quality: 30,
                    top_kbps: 24_357,
                    b_frames: 2,
                    hdr: false,
                }],
                lighter: false,
            },
        };

        assert_eq!(
            encode(&start),
            "{\"command\":\"start\",\"file\":\"a.mp4\",\"video\":{\"attempts\":[{\
             \"encoder\":\"obs_nvenc_h264_tex\",\"height\":1080,\"frames_per_second\":60,\
             \"quality\":30,\"top_kbps\":24357,\"b_frames\":2}]}}\n"
        );
        assert_eq!(decode::<Command>(&encode(&start)), Some(start));
    }

    #[test]
    fn an_encoder_that_failed_is_named_with_its_reason() {
        assert_eq!(
            encode(&Event::EncoderFailed {
                encoder: "obs_nvenc_hevc_tex".into(),
                reason: "no session".into(),
            }),
            "{\"event\":\"encoder_failed\",\"encoder\":\"obs_nvenc_hevc_tex\",\
             \"reason\":\"no session\"}\n"
        );
    }
    #[test]
    fn the_sound_rows_travel_with_the_game_they_are_for() {
        let sound = Command::Sound {
            sound: SoundSettings::default(),
            game: Some("deadlock.exe".into()),
        };

        let line = encode(&sound);

        assert!(line.starts_with("{\"command\":\"sound\",\"sound\":{\"rows\":["));
        assert!(line.ends_with(",\"game\":\"deadlock.exe\"}\n"));
        assert_eq!(decode::<Command>(&line), Some(sound));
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
                ring: None,
            }),
        };

        assert_eq!(
            encode(&keep),
            "{\"command\":\"replay\",\"keep\":{\"full\":{\"seconds\":300,\"megabytes\":823},\
             \"quick\":null,\
             \"video\":{\"attempts\":[]}}}\n"
        );
        assert_eq!(decode::<Command>(&encode(&keep)), Some(keep));
        assert_eq!(
            encode(&Command::Replay { keep: None }),
            "{\"command\":\"replay\",\"keep\":null}\n"
        );
    }

    // Instant replay on disk (#82).
    #[test]
    fn instant_replay_on_disk_is_asked_for_with_its_ring_file() {
        let keep = Command::Replay {
            keep: Some(ReplayKeep {
                full: Kept {
                    seconds: 300,
                    megabytes: 823,
                },
                quick: None,
                video: VideoSettings::default(),
                ring: Some(RingAsk {
                    file: "C:/Data/replay-1.ring".into(),
                    megabytes: 2011,
                }),
            }),
        };

        let line = encode(&keep);

        assert!(
            line.ends_with(",\"ring\":{\"file\":\"C:/Data/replay-1.ring\",\"megabytes\":2011}}}\n"),
            "{line}"
        );
        assert_eq!(decode::<Command>(&line), Some(keep));
        assert_eq!(
            encode(&Command::SealReplay),
            "{\"command\":\"seal_replay\"}\n"
        );
        assert_eq!(
            decode::<Event>("{\"event\":\"replay_ring_failed\",\"reason\":\"the disk is full\"}"),
            Some(Event::ReplayRingFailed {
                reason: "the disk is full".into()
            })
        );
        assert_eq!(
            decode::<Event>("{\"event\":\"replay_sealed\"}"),
            Some(Event::ReplaySealed)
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

    #[test]
    fn a_screenshot_names_its_file_both_ways() {
        let file = PathBuf::from("C:/Videos/Deadlock 2026-12-10 14.03.22.png");
        assert_eq!(
            encode(&Command::Screenshot { file: file.clone() }),
            "{\"command\":\"screenshot\",\"file\":\"C:/Videos/Deadlock 2026-12-10 14.03.22.png\"}\n"
        );
        assert_eq!(
            encode(&Event::Screenshot {
                file: PathBuf::from("a.png"),
                silent: false
            }),
            "{\"event\":\"screenshot\",\"file\":\"a.png\"}\n"
        );
        assert_eq!(
            decode::<Event>("{\"event\":\"screenshot\",\"file\":\"a.png\",\"silent\":true}"),
            Some(Event::Screenshot {
                file: PathBuf::from("a.png"),
                silent: true
            })
        );
    }

    #[test]
    fn a_lighter_start_says_so_and_frame_counts_are_an_event() {
        let start = Command::Start {
            file: PathBuf::from("a.mp4"),
            video: VideoSettings {
                attempts: Vec::new(),
                lighter: true,
            },
        };
        assert_eq!(
            encode(&start),
            "{\"command\":\"start\",\"file\":\"a.mp4\",\"video\":{\"attempts\":[],\
             \"lighter\":true}}\n"
        );
        assert_eq!(decode::<Command>(&encode(&start)), Some(start));

        let counts = Event::FrameCounts {
            counts: FrameCounts {
                rendered: 600,
                lagged: 12,
                encoded: 590,
                skipped: 3,
            },
        };
        assert_eq!(
            encode(&counts),
            "{\"event\":\"frame_counts\",\"counts\":{\"rendered\":600,\"lagged\":12,\
             \"encoded\":590,\"skipped\":3}}\n"
        );
        assert_eq!(decode::<Event>(&encode(&counts)), Some(counts));
    }

    // HDR recordings (#88).
    #[test]
    fn hdr_is_named_only_when_it_is_asked_for_or_recorded() {
        let attempt = |hdr| Attempt {
            encoder: "obs_nvenc_hevc_tex".into(),
            height: 1440,
            frames_per_second: 60,
            quality: 30,
            top_kbps: 28_750,
            b_frames: 2,
            hdr,
        };
        let normal = "{\"encoder\":\"obs_nvenc_hevc_tex\",\"height\":1440,\
                      \"frames_per_second\":60,\"quality\":30,\"top_kbps\":28750,\"b_frames\":2}";
        assert_eq!(serde_json::to_string(&attempt(false)).unwrap(), normal);
        assert_eq!(
            serde_json::from_str::<Attempt>(normal).unwrap(),
            attempt(false)
        );
        let json = serde_json::to_string(&attempt(true)).unwrap();
        assert!(json.ends_with(",\"hdr\":true}"), "{json}");
        assert_eq!(
            serde_json::from_str::<Attempt>(&json).unwrap(),
            attempt(true)
        );

        let started = |hdr| Event::Started {
            file: "a.mp4".into(),
            encoder: "obs_nvenc_hevc_tex".into(),
            hardware: true,
            hdr,
        };
        let normal = "{\"event\":\"started\",\"file\":\"a.mp4\",\
                      \"encoder\":\"obs_nvenc_hevc_tex\",\"hardware\":true}";
        assert_eq!(encode(&started(false)).trim_end(), normal);
        assert_eq!(decode::<Event>(normal), Some(started(false)));
        assert_eq!(
            decode::<Event>(&encode(&started(true))),
            Some(started(true))
        );
    }

    // Look back (#89).
    #[test]
    fn whether_the_app_s_sound_is_recorded_is_asked_and_answered() {
        assert_eq!(encode(&Command::AppSound), "{\"command\":\"app_sound\"}\n");
        assert_eq!(
            encode(&Event::AppSound { recorded: true }),
            "{\"event\":\"app_sound\",\"recorded\":true}\n"
        );
        assert_eq!(
            decode::<Event>("{\"event\":\"app_sound\",\"recorded\":false}"),
            Some(Event::AppSound { recorded: false })
        );
    }
}
