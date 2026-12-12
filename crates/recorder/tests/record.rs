//! Real recordings through the real recorder process and OBS's engine.
//!
//! These need Windows, the OBS runtime beside the exe (the build script
//! puts it there) and a desktop to record, so they are ignored by default.
//! CI's `recorder` job runs them:
//! `cargo test -p recorder-process --test record -- --ignored --nocapture`.
#![cfg(windows)]

use std::time::Duration;

use recorder_core::mp4;
use recorder_core::recorder_process::protocol::{
    Capture, Command, Event, FollowedGame, VideoSettings,
};
use recorder_core::recorder_process::{Notice, RecorderProcess};

const WAIT: Duration = Duration::from_secs(60);

fn recorder_process() -> RecorderProcess {
    RecorderProcess::new(env!("CARGO_BIN_EXE_recorder-process"))
}

#[test]
#[ignore = "records the real screen"]
fn obs_s_engine_comes_up_in_the_recorder_process() {
    let mut process = recorder_process();
    process.start().unwrap();

    let first = process.next(WAIT);

    println!("the recorder process said: {first:?}");
    assert!(
        matches!(first, Some(Notice::Event(Event::Ready { .. }))),
        "{first:?}"
    );
}

#[test]
#[ignore = "records the real screen"]
fn three_seconds_of_the_screen_become_a_normal_mp4() {
    let folder = tempfile::tempdir().unwrap();
    let mut process = recorder_process();

    let recording = process
        .record_for(
            folder.path().join("three-seconds.mp4"),
            VideoSettings::default(),
            Duration::from_secs(3),
        )
        .unwrap();

    println!("recorded: {recording:#?}");
    let facts = recording.facts;
    assert_eq!(facts.video_tracks, 1);
    assert!(facts.width > 0 && facts.height > 0);
    assert!(!facts.fragmented, "a clean stop leaves a normal MP4");
    assert_eq!(
        facts.audio_tracks, 5,
        "the full mix and a track for each of the four standard sound rows"
    );
    let seconds = facts.duration.expect("a normal MP4 states its length");
    assert!(
        (Duration::from_secs(2)..Duration::from_secs(6)).contains(&seconds),
        "{seconds:?}"
    );
}

#[test]
#[ignore = "records the real screen"]
fn a_recorder_process_killed_while_recording_leaves_a_readable_file() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("cut-short.mp4");
    let mut process = recorder_process();
    process.start().unwrap();
    assert!(matches!(
        process.next(WAIT),
        Some(Notice::Event(Event::Ready { .. }))
    ));
    process
        .send(&Command::Start {
            file: file.clone(),
            video: VideoSettings::default(),
        })
        .unwrap();
    let started = process.next(WAIT);
    assert!(
        matches!(started, Some(Notice::Event(Event::Started { .. }))),
        "{started:?}"
    );
    // Hybrid MP4 writes a fragment every few seconds.
    std::thread::sleep(Duration::from_secs(8));

    let killed = std::process::Command::new("taskkill")
        .args(["/F", "/PID", &process.id().unwrap().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    assert!(matches!(process.next(WAIT), Some(Notice::Exited(_))));

    let facts = mp4::facts(&file).unwrap();
    println!("left behind: {facts:#?}");
    assert_eq!(facts.video_tracks, 1);
    assert!(facts.fragmented, "the file is still in its recorded form");
}

#[test]
#[ignore = "records the real screen"]
fn a_followed_game_that_is_not_in_front_is_recorded_from_the_screen() {
    let mut process = recorder_process();
    process.start().unwrap();
    assert!(matches!(
        process.next(WAIT),
        Some(Notice::Event(Event::Ready { .. }))
    ));

    // No such game runs, so the game capture is made, aimed at nothing and
    // never shown. What comes back proves OBS made it and the engine ticks.
    process
        .send(&Command::Follow {
            game: Some(FollowedGame {
                process: "no-such-game.exe".into(),
                sure: true,
            }),
        })
        .unwrap();
    let said = process.next(WAIT);

    println!("the recorder process said: {said:?}");
    assert_eq!(
        said,
        Some(Notice::Event(Event::Capture {
            capture: Capture::Screen,
            reason: "the game is not in front".into(),
            gave_up: false,
        }))
    );
}
