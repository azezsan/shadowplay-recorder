//! The setup checklist's test recording: proves the whole chain by
//! recording for a few seconds. `Engine::test_recording` decides whether one
//! may run and the recorder runs it (`Recorder::test_recording`).
//!
//! `run` is ShadowPlay's: it sends the start command, waits a few seconds,
//! sends the stop and checks that a recording appeared in the recordings
//! folder.
//!
//! As in a match, the file is the proof and a command sent without a reply
//! counts as sent. The stop is only sent once the file exists, because a stop
//! with nothing recording would start a recording instead.
//!
//! So that the test never leaves a recording running, a file that is slow to
//! appear is still waited for, for `late_file_grace`, and stopped once it
//! does. A file that never appears in the folder may still be recording
//! somewhere else; that cannot be seen from here, so the error tells the
//! user to check, rather than sending a blind stop.
//! `Engine::test_recording` refuses the test during a match, so it can never
//! interfere with a real recording.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::overlay::{OverlayError, RecordChannel, RecordCommand};
use crate::session::Phase;
use crate::shadowplay::{newest_recording_since, send};

/// How long the test records and waits for its file.
#[derive(Debug, Clone, Copy)]
pub struct TestRecordingTiming {
    /// How long the test records before sending the stop.
    pub length: Duration,
    /// How long after `length` a late file is still waited for.
    pub late_file_grace: Duration,
    /// How often the folder is checked while waiting.
    pub poll: Duration,
}

impl Default for TestRecordingTiming {
    fn default() -> Self {
        Self {
            length: Duration::from_secs(5),
            late_file_grace: Duration::from_secs(15),
            poll: Duration::from_millis(500),
        }
    }
}

/// Why a test recording failed or was refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TestRecordingError {
    /// The recorder is in a match or recording one; the test would get in
    /// its way.
    Busy { phase: Phase },
    /// No recordings folder is set, so the result could not be checked.
    NoRecordingsFolder,
    /// The overlay's debug port could not be reached; nothing was sent.
    OverlayUnreachable { detail: String },
    /// The overlay answered and refused the start command.
    StartRejected { detail: String },
    /// The start was sent but no file appeared in the recordings folder,
    /// which usually means ShadowPlay saves somewhere else.
    NoRecordingAppeared { folder: String },
    /// A recording started but the stop failed, so it may still be running.
    StopFailed { recording: String, detail: String },
    /// The built-in recorder could not make the recording. `detail` is a
    /// sentence saying why.
    RecorderFailed { detail: String },
}

/// The phases in which a test recording may run.
pub fn allowed_in(phase: Phase) -> bool {
    matches!(phase, Phase::Idle | Phase::GameRunning)
}

/// Runs ShadowPlay's test against `folder` and returns the recording's path.
pub(crate) fn run(
    channel: &mut impl RecordChannel,
    folder: &Path,
    timing: TestRecordingTiming,
) -> Result<PathBuf, TestRecordingError> {
    log::info!("test recording: starting");
    let since = SystemTime::now();
    send(channel, RecordCommand::Start).map_err(|e| match e {
        OverlayError::Rejected(detail) => TestRecordingError::StartRejected { detail },
        e => TestRecordingError::OverlayUnreachable {
            detail: e.to_string(),
        },
    })?;
    thread::sleep(timing.length);

    let Some(recording) = wait_for_recording(folder, since, timing) else {
        log::warn!("test recording: no recording appeared in {folder:?}");
        return Err(TestRecordingError::NoRecordingAppeared {
            folder: folder.to_string_lossy().into_owned(),
        });
    };
    send(channel, RecordCommand::Stop).map_err(|e| TestRecordingError::StopFailed {
        recording: recording.to_string_lossy().into_owned(),
        detail: e.to_string(),
    })?;
    log::info!(
        "test recording: passed, recorded {}",
        recording.to_string_lossy()
    );
    Ok(recording)
}

/// The newest recording since `since`, waiting up to the grace period for
/// one that is late.
fn wait_for_recording(
    folder: &Path,
    since: SystemTime,
    timing: TestRecordingTiming,
) -> Option<PathBuf> {
    let deadline = Instant::now() + timing.late_file_grace;
    loop {
        if let Some(recording) = newest_recording_since(folder, since) {
            return Some(recording);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(timing.poll);
    }
}
