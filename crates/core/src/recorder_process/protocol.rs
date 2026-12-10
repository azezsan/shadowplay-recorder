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
    fn an_event_survives_the_trip() {
        let started = Event::Started {
            file: PathBuf::from("a b/é.mp4"),
            encoder: "obs_nvenc_h264_tex".into(),
            hardware: true,
        };

        assert_eq!(decode::<Event>(&encode(&started)), Some(started));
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
}
