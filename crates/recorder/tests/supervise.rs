//! The app's side of the recorder process, against the real process running
//! its stand-in engine: the pipe, the messages, and noticing its death.

use std::path::PathBuf;
use std::time::Duration;

use recorder_core::recorder_process::protocol::{Command, EngineKind, Event, VideoSettings};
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

fn kill(id: u32) {
    let id = id.to_string();
    let status = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &id])
            .status()
    } else {
        std::process::Command::new("kill").args(["-9", &id]).status()
    };
    assert!(status.unwrap().success());
}
