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

    // Recovery (#84).
    /// Build the capture again: stop what records, finishing its file, then
    /// let go of every encoder and writer so the next recording gets new
    /// ones. A recording that was stopped for it is answered by
    /// [`Event::Stopped`] or [`Event::StopFailed`] first; the rebuild itself
    /// by [`Event::Rebuilt`] or [`Event::RebuildFailed`].
    Rebuild,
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
}
