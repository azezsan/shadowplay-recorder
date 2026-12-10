//! The messages the app and the recorder process exchange. Both sides use
//! these types, so neither can drift from the other.
//!
//! A message is one JSON object on one line. The app writes [`Command`]s to
//! the recorder process's standard input and reads [`Event`]s from its
//! standard output; the process's standard error carries its log.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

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
    /// Say how far the recording has got. Answered by [`Event::Progress`],
    /// recording or not, so it also shows the process still answers.
    Progress,
    /// Stop whatever records, then exit.
    Shutdown,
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

    // Quality and encoders (#78).
    /// An encoder a start tried would not start, whatever it was asked for.
    /// Sent before the start's own answer, once per encoder that failed.
    EncoderFailed {
        encoder: String,
        reason: String,
    },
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
                }],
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
}
