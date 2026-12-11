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
            hdr: false,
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

// Recording lighter (#85).
#[test]
fn the_stand_in_takes_a_lighter_start_and_keeps_no_frame_counters() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("lighter.mp4");
    let mut process = started_and_ready();

    process
        .send(&Command::Start {
            file: file.clone(),
            video: VideoSettings {
                attempts: Vec::new(),
                lighter: true,
            },
        })
        .unwrap();
    assert!(matches!(next_event(&mut process), Event::Started { .. }));
    process.send(&Command::Progress).unwrap();
    process.send(&Command::Stop).unwrap();

    // Progress is followed by the stop's answer, with no counters between.
    assert_eq!(
        next_event(&mut process),
        Event::Progress { frames: Some(0) }
    );
    assert_eq!(next_event(&mut process), Event::Stopped { file });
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

// Screenshots (#83).

#[test]
fn the_stand_in_takes_a_screenshot_of_a_made_up_picture_with_nothing_recording() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("Deadlock 2026-12-10 14.03.22.png");
    let mut process = started_and_ready();

    process
        .send(&Command::Screenshot { file: file.clone() })
        .unwrap();

    assert_eq!(
        next_event(&mut process),
        Event::Screenshot {
            file: file.clone(),
            silent: false
        }
    );
    let picture = recorder_process::screenshot::read(&file).unwrap();
    assert_eq!((picture.width, picture.height), (320, 180));
    // White on the left, black on the right.
    assert_eq!(picture.rgb[..3], [255, 255, 255]);
    assert_eq!(picture.rgb[319 * 3..320 * 3], [0, 0, 0]);
    // Only the screenshot is in the folder: its temporary name is gone.
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn the_built_in_recorder_gets_a_screenshot_from_the_real_process() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("shot.png");
    let mut recorder = BuiltInRecorder::new(stand_in(), ThisPc::default());
    recorder.set_recordings_folder(folder.path());
    let began = Instant::now();
    while recorder.take_screenshot(&file).is_err() {
        assert!(began.elapsed() < WAIT, "the recorder process never came up");
        std::thread::sleep(Duration::from_millis(20));
        recorder.tick(began.elapsed());
    }

    let shot = loop {
        assert!(began.elapsed() < WAIT, "no screenshot came");
        recorder.tick(began.elapsed());
        if let Some(shot) = recorder.shots().pop() {
            break shot;
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    assert_eq!(
        shot,
        recorder_core::recorder::Shot::Taken {
            file: file.clone(),
            silent: false
        }
    );
    assert!(file.exists());
}

// HDR recordings (#88).
#[test]
fn an_hdr_start_reaches_the_process_and_its_answer_says_hdr() {
    use recorder_core::recorder_process::protocol::Attempt;
    let folder = tempfile::tempdir().unwrap();
    let mut process = started_and_ready();
    let attempt = |hdr| Attempt {
        encoder: "obs_nvenc_hevc_tex".into(),
        height: 1440,
        frames_per_second: 60,
        quality: 30,
        top_kbps: 28_750,
        b_frames: 2,
        hdr,
    };

    for (name, hdr) in [("hdr.mp4", true), ("normal.mp4", false)] {
        let file = folder.path().join(name);
        process
            .send(&Command::Start {
                file: file.clone(),
                video: VideoSettings {
                    attempts: vec![attempt(hdr)],
                    ..VideoSettings::default()
                },
            })
            .unwrap();
        // The stand-in takes the first way at its word.
        assert_eq!(
            next_event(&mut process),
            Event::Started {
                file: file.clone(),
                encoder: "none".into(),
                hardware: false,
                hdr,
            }
        );
        process.send(&Command::Stop).unwrap();
        assert_eq!(next_event(&mut process), Event::Stopped { file });
    }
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
        ring: None,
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

// Look back (#89).
#[test]
fn the_stand_in_says_the_app_s_own_sounds_are_not_recorded() {
    let mut process = started_and_ready();

    process.send(&Command::AppSound).unwrap();

    assert_eq!(
        next_event(&mut process),
        Event::AppSound { recorded: false }
    );
}
