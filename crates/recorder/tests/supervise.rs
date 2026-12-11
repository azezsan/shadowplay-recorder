//! The app's side of the recorder process, against the real process running
//! its stand-in engine: the pipe, the messages, and noticing its death.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use recorder_core::built_in::{BuiltInRecorder, Readiness, ThisPc};
use recorder_core::recorder::Recorder;

use recorder_core::recorder_process::protocol::{
    Command, EngineKind, Event, FollowedGame, Kept, ReplayKeep, VideoSettings,
};
use recorder_core::recorder_process::{Notice, RecorderProcess, STAND_IN};

const WAIT: Duration = Duration::from_secs(20);

fn stand_in() -> RecorderProcess {
    RecorderProcess::new(env!("CARGO_BIN_EXE_recorder-process")).with_argument(STAND_IN)
}

fn next_event(process: &mut RecorderProcess) -> Event {
    match process.next(WAIT) {
        Some(Notice::Event(event)) => event,
        other => panic!("expected an event, got {other:?}"),
    }
}

fn started_and_ready() -> RecorderProcess {
    let mut process = stand_in();
    process.start().unwrap();
    assert!(matches!(
        next_event(&mut process),
        Event::Ready {
            engine: EngineKind::StandIn,
            ..
        }
    ));
    process
}

#[test]
fn the_stand_in_answers_a_start_and_a_stop_and_records_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.mp4");
    let mut process = started_and_ready();

    process
        .send(&Command::Start {
            file: file.clone(),
            video: VideoSettings::default(),
        })
        .unwrap();
    assert_eq!(
        next_event(&mut process),
        Event::Started {
            file: file.clone(),
            encoder: "none".into(),
            hardware: false,
        }
    );
    process.send(&Command::Stop).unwrap();

    assert_eq!(
        next_event(&mut process),
        Event::Stopped { file: file.clone() }
    );
    assert!(!file.exists());
}

#[test]
fn following_a_game_is_taken_and_not_answered() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.mp4");
    let mut process = started_and_ready();

    process
        .send(&Command::Follow {
            game: Some(FollowedGame {
                process: "deadlock.exe".into(),
                sure: true,
            }),
        })
        .unwrap();
    process
        .send(&Command::Start {
            file: file.clone(),
            video: VideoSettings::default(),
        })
        .unwrap();

    // The stand-in captures nothing, so it has nothing to say about it.
    assert!(matches!(next_event(&mut process), Event::Started { .. }));
}

#[test]
fn a_process_that_dies_is_noticed_and_can_be_started_again() {
    let mut process = started_and_ready();

    process.send(&Command::Shutdown).unwrap();
    assert_eq!(process.next(WAIT), Some(Notice::Exited(Some(0))));
    assert!(!process.is_running());
    assert!(process.send(&Command::Stop).is_err());

    process.start().unwrap();

    assert!(matches!(next_event(&mut process), Event::Ready { .. }));
    assert!(process.is_running());
}

#[test]
fn a_process_killed_from_outside_is_noticed() {
    let mut process = started_and_ready();

    kill(process.id().unwrap());

    assert!(matches!(process.next(WAIT), Some(Notice::Exited(_))));
    assert!(!process.is_running());
}

#[test]
fn a_program_that_is_not_there_fails_to_start() {
    let mut process = RecorderProcess::new(PathBuf::from("no-such-recorder-process"));

    assert!(process.start().is_err());
    assert!(!process.is_running());
    assert_eq!(process.next(Duration::from_millis(1)), None);
}

#[test]
fn a_short_recording_with_the_stand_in_says_nothing_was_recorded() {
    let folder = tempfile::tempdir().unwrap();
    let mut process = stand_in();

    let result = process.record_for(
        folder.path().join("test.mp4"),
        VideoSettings::default(),
        Duration::from_millis(10),
    );

    assert_eq!(
        result.unwrap_err(),
        "The stand-in recorder answered and recorded nothing. Real recording needs Windows."
    );
    assert!(
        process.is_running(),
        "the process stays up for the next one"
    );
}

#[test]
fn a_short_recording_after_the_process_died_starts_a_new_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut process = started_and_ready();
    kill(process.id().unwrap());
    let record = |process: &mut RecorderProcess| {
        process.record_for(
            folder.path().join("test.mp4"),
            VideoSettings::default(),
            Duration::from_millis(10),
        )
    };

    let first = record(&mut process).unwrap_err();
    let second = record(&mut process).unwrap_err();

    assert!(
        first.starts_with("The recorder process stopped by itself"),
        "{first}"
    );
    assert!(
        second.starts_with("The stand-in recorder answered"),
        "{second}"
    );
}

#[test]
fn a_short_recording_with_no_recorder_process_says_so() {
    let mut process = RecorderProcess::new(PathBuf::from("no-such-recorder-process"));

    let error = process
        .record_for("test.mp4".into(), VideoSettings::default(), Duration::ZERO)
        .unwrap_err();

    assert!(
        error.starts_with("The recorder process could not be started"),
        "{error}"
    );
}

#[test]
fn progress_is_answered_with_no_frames_while_nothing_records() {
    let mut process = started_and_ready();

    process.send(&Command::Progress).unwrap();

    assert_eq!(
        next_event(&mut process),
        Event::Progress { frames: Some(0) }
    );
}

#[test]
fn the_built_in_recorder_starts_the_process_and_knows_a_stand_in() {
    let mut recorder = BuiltInRecorder::new(stand_in(), ThisPc::default());
    assert_eq!(recorder.readiness(), Readiness::Starting);

    let begun = Instant::now();
    while recorder.readiness() != Readiness::StandIn {
        assert!(begun.elapsed() < WAIT, "{:?}", recorder.readiness());
        recorder.tick(begun.elapsed());
        std::thread::sleep(Duration::from_millis(20));
    }

    assert!(recorder.test_recording().is_err(), "it records nothing");
}

#[test]
fn the_sound_rows_are_taken_without_an_answer_and_the_process_goes_on() {
    let mut process = started_and_ready();

    process
        .send(&Command::Sound {
            sound: recorder_core::sound::SoundSettings::default(),
            game: Some("deadlock.exe".into()),
        })
        .unwrap();
    process.send(&Command::Progress).unwrap();

    assert_eq!(
        next_event(&mut process),
        Event::Progress { frames: Some(0) }
    );
}

fn kill(id: u32) {
    let id = id.to_string();
    let status = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &id])
            .status()
    } else {
        std::process::Command::new("kill")
            .args(["-9", &id])
            .status()
    };
    assert!(status.unwrap().success());
}

// Instant replay (#81).
#[test]
fn the_stand_in_keeps_instant_replay_in_name_and_saves_no_clip() {
    let folder = tempfile::tempdir().unwrap();
    let clip = folder.path().join(".clip.mp4");
    let mut process = started_and_ready();
    let keep = ReplayKeep {
        full: Kept {
            seconds: 300,
            megabytes: 787,
        },
        quick: None,
        video: VideoSettings::default(),
    };

    process.send(&Command::Replay { keep: Some(keep) }).unwrap();
    assert_eq!(next_event(&mut process), Event::ReplayStarted);
    process.send(&Command::Progress).unwrap();
    assert_eq!(
        next_event(&mut process),
        Event::Progress { frames: Some(0) }
    );
    assert_eq!(
        next_event(&mut process),
        Event::ReplayProgress { frames: Some(0) }
    );
    process
        .send(&Command::SaveReplay {
            file: clip.clone(),
            quick: false,
        })
        .unwrap();

    // Answered within a tick, and nothing is written.
    assert_eq!(
        next_event(&mut process),
        Event::ReplaySaved { file: clip.clone() }
    );
    assert!(!clip.exists());
    process.send(&Command::Replay { keep: None }).unwrap();
    assert_eq!(
        next_event(&mut process),
        Event::ReplayEnded {
            reason: "stopped".into()
        }
    );
}
