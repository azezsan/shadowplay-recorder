//! The recorder process: the child process that hosts OBS's engine for the
//! built-in recorder, so that a graphics driver crash cannot take the app
//! down (`docs/adr/0004-built-in-recorder-only.md`).
//!
//! The app starts it and talks to it over its standard input and output,
//! in the messages of `recorder_core::recorder_process::protocol`. [`serve`]
//! is that conversation; an [`Engine`] is what does the recording:
//!
//! - `capture` is OBS's engine through the libobs bindings. It exists on
//!   Windows only, and is the one place the bindings are used.
//! - `stand_in` records nothing. It is the engine everywhere else.
//! - `choice` holds the rules for which capture gives the picture, the
//!   game capture, a chosen app's window or the screen, and `black` tells
//!   a black picture.
//! - `encoder` holds the rules for setting up a video encoder. Which one is
//!   tried, and in what order, is the app's plan.
//! - `obs_runtime` pins the OBS build that ships with the app.
//! - `sound` holds the rules for recording sound: which capture feeds
//!   which sound row and track, and what stands in for one that fails.
//! - `screenshot` writes a still of the picture as a PNG.
//!
//! The process ends when it is told to shut down or its input closes, which
//! is what happens when the app dies. Either way a recording in progress is
//! stopped first, so its file is finished.

pub mod black;
#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
mod capture_sound;
pub mod choice;
pub mod encoder;
pub mod obs_runtime;
pub mod screenshot;
pub mod sound;
pub mod stand_in;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use recorder_core::recorder_process::protocol::{
    self, Command, EngineKind, Event, FollowedGame, FrameCounts, VideoSettings,
};
use recorder_core::sound::SoundSettings;

pub use crate::screenshot::Picture;

/// How often an engine is given a moment of its own, commands or not. The
/// capture rules count in tenths of seconds, so a few times a second.
pub const TICK: Duration = Duration::from_millis(250);

/// What records. One recording at a time; [`serve`] sees to that.
pub trait Engine {
    fn kind(&self) -> EngineKind;
    /// The engine's own version.
    fn version(&self) -> String;
    /// Starts recording the main screen into `file`, in the first of the
    /// ways `video` lists that starts. Returns once the recording has begun.
    fn start(&mut self, file: &Path, video: &VideoSettings) -> Result<Started, String>;
    /// The encoders the last start tried and could not start in any of the
    /// ways listed for them, each with its reason. Asked once after every
    /// start, whether it succeeded or not.
    fn failed_encoders(&mut self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Stops the recording and returns once its file is complete.
    fn stop(&mut self) -> Result<(), String>;
    /// The engine's names for the video encoders it found, in the order a
    /// recording tries them.
    fn encoders(&mut self) -> Vec<String>;
    /// How many encoded pictures went into the file of the recording in
    /// progress. `None` when the engine cannot tell.
    fn frames(&mut self) -> Option<u64>;
    /// The game to capture from now on, or none. An engine that only
    /// captures the screen has nothing to do.
    fn follow(&mut self, _game: Option<FollowedGame>) {}
    /// A moment of the engine's own, every [`TICK`], recording or not.
    /// Returns what it has to tell the app.
    fn tick(&mut self) -> Vec<Event> {
        Vec::new()
    }

    /// The sound rows to record from now on, and the executable name of
    /// the game the Game row is for. Levels and mutes apply at once. An
    /// engine that records no sound has nothing to do.
    fn sound(&mut self, _sound: SoundSettings, _game: Option<String>) {}

    // Recovery (#84).
    /// Builds the capture again: lets go of every encoder and file writer,
    /// so the next recording gets new ones. Only called while nothing
    /// records.
    fn rebuild(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Whether the graphics device was lost since this was last asked.
    fn device_lost(&mut self) -> bool {
        false
    }

    // Chosen apps (#86).
    /// The apps to record instead of the full screen from now on, by exe
    /// name. None means the full screen. An engine that only captures the
    /// screen has nothing to do.
    fn choose_apps(&mut self, _apps: Vec<String>) {}

    // Hotkeys (#80).
    /// Pauses the recording in progress, or lets it go on, in the same
    /// file. Returns once that is so.
    fn pause(&mut self, _paused: bool) -> Result<(), String> {
        Err("this engine cannot pause a recording".into())
    }

    // Screenshots (#83).
    /// The picture as it is now, from whichever capture gives it and at
    /// that capture's own size, recording or not. It must not change what
    /// is captured: a game is never attached to for it.
    fn picture(&mut self) -> Result<Picture, String> {
        Err("this engine takes no screenshots".into())
    }
    /// Whether the app's own sounds are being recorded just now, so that a
    /// shutter sound would be heard in a recording.
    fn hears_the_app(&self) -> bool {
        false
    }

    // Recording lighter (#85).
    /// The engine's frame counters: pictures drawn late and pictures the
    /// encoder did not take. `None` for an engine that keeps none.
    fn frame_counts(&mut self) -> Option<FrameCounts> {
        None
    }
}

/// Where commands come from, a line each.
pub trait Commands {
    /// The next line, waiting at most `wait` for it.
    fn next(&mut self, wait: Duration) -> Next;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Line(String),
    /// Nothing came in time.
    Quiet,
    /// Nothing will come: the app closed its end or died.
    Closed,
}

/// The lines of `input`, read on a thread of their own so that waiting for
/// one can end. The thread lives until `input` ends, or the process does.
pub fn lines(input: impl BufRead + Send + 'static) -> impl Commands {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in input.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    Lines(receiver)
}

struct Lines(Receiver<String>);

impl Commands for Lines {
    fn next(&mut self, wait: Duration) -> Next {
        match self.0.recv_timeout(wait) {
            Ok(line) => Next::Line(line),
            Err(RecvTimeoutError::Timeout) => Next::Quiet,
            Err(RecvTimeoutError::Disconnected) => Next::Closed,
        }
    }
}

/// How a recording began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The engine's name for the video encoder in use.
    pub encoder: String,
    pub hardware: bool,
    /// The recording is HDR10 (#88).
    pub hdr: bool,
}

/// Runs the recorder process's side of the conversation: starts the engine,
/// says whether it came up, then answers each command on `commands` with an
/// event on `events` until told to shut down or `commands` ends. Between
/// commands the engine gets its ticks.
pub fn serve<E: Engine>(
    engine: impl FnOnce() -> Result<E, String>,
    mut commands: impl Commands,
    mut events: impl Write,
) {
    let mut say = |event: Event| {
        let sent = events
            .write_all(protocol::encode(&event).as_bytes())
            .and_then(|()| events.flush());
        if let Err(e) = sent {
            log::warn!("could not send {event:?}: {e}");
        }
    };
    let mut engine = match engine() {
        Ok(engine) => engine,
        Err(reason) => return say(Event::EngineFailed { reason }),
    };
    say(Event::Ready {
        engine: engine.kind(),
        version: engine.version(),
        encoders: engine.encoders(),
    });

    let mut recording: Option<PathBuf> = None;
    let mut ticked = Instant::now();
    loop {
        let line = match commands.next(TICK.saturating_sub(ticked.elapsed())) {
            Next::Line(line) => Some(line),
            Next::Quiet => None,
            Next::Closed => break,
        };
        if line.is_none() || ticked.elapsed() >= TICK {
            ticked = Instant::now();
            engine.tick().into_iter().for_each(&mut say);
        }
        let Some(line) = line else {
            continue;
        };
        let Some(command) = protocol::decode::<Command>(&line) else {
            log::warn!("not a command: {line}");
            continue;
        };
        match command {
            Command::Start { .. } if recording.is_some() => say(Event::StartFailed {
                reason: "a recording is already running".into(),
            }),
            Command::Start { file, video } => {
                let outcome = engine.start(&file, &video);
                for (encoder, reason) in engine.failed_encoders() {
                    say(Event::EncoderFailed { encoder, reason });
                }
                say(match outcome {
                    Ok(started) => {
                        recording = Some(file.clone());
                        Event::Started {
                            file,
                            encoder: started.encoder,
                            hardware: started.hardware,
                            hdr: started.hdr,
                        }
                    }
                    Err(reason) => Event::StartFailed { reason },
                });
            }
            Command::Stop => say(match recording.take() {
                None => Event::StopFailed {
                    reason: "nothing is recording".into(),
                },
                Some(file) => match engine.stop() {
                    Ok(()) => Event::Stopped { file },
                    Err(reason) => Event::StopFailed { reason },
                },
            }),
            Command::Follow { game } => engine.follow(game),
            Command::Progress => {
                say(Event::Progress {
                    frames: match recording {
                        Some(_) => engine.frames(),
                        None => Some(0),
                    },
                });
                // Recording lighter (#85): the counters say nothing of a
                // game while nothing is recorded.
                if recording.is_some()
                    && let Some(counts) = engine.frame_counts()
                {
                    say(Event::FrameCounts { counts });
                }
            }
            Command::Shutdown => break,
            // Recovery (#84).
            Command::Rebuild => {
                if let Some(file) = recording.take() {
                    say(match engine.stop() {
                        Ok(()) => Event::Stopped { file },
                        Err(reason) => Event::StopFailed { reason },
                    });
                }
                say(match engine.rebuild() {
                    Ok(()) => Event::Rebuilt,
                    Err(reason) => Event::RebuildFailed { reason },
                });
            }
            Command::Apps { apps } => engine.choose_apps(apps),
            // Hotkeys (#80).
            Command::Pause { paused } => say(match &recording {
                None => Event::PauseFailed {
                    reason: "nothing is recording".into(),
                },
                Some(_) => match engine.pause(paused) {
                    Ok(()) => Event::Paused { paused },
                    Err(reason) => Event::PauseFailed { reason },
                },
            }),

            Command::Sound { sound, game } => engine.sound(sound, game),

            // Screenshots (#83).
            Command::Screenshot { file } => {
                let saved = engine
                    .picture()
                    .and_then(|picture| screenshot::save(&picture, &file));
                say(match saved {
                    Ok(()) => Event::Screenshot {
                        file,
                        silent: engine.hears_the_app(),
                    },
                    Err(reason) => Event::ScreenshotFailed { file, reason },
                });
            }
        }
        // Looked at after every command; the app asks for progress often
        // enough that a loss is told within seconds.
        if engine.device_lost() {
            say(Event::DeviceLost);
        }
    }
    if recording.is_some()
        && let Err(reason) = engine.stop()
    {
        log::warn!("could not finish the recording on the way out: {reason}");
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io::Cursor;
    use std::rc::Rc;

    use super::*;

    /// Commands and quiet moments in a set order, then the end.
    struct Script(VecDeque<Next>);

    impl Script {
        fn of(commands: &[Command]) -> Self {
            Self(
                commands
                    .iter()
                    .map(|command| Next::Line(protocol::encode(command)))
                    .collect(),
            )
        }
    }

    impl Commands for Script {
        fn next(&mut self, _wait: Duration) -> Next {
            self.0.pop_front().unwrap_or(Next::Closed)
        }
    }

    /// An engine that notes what it was asked and does as its knobs say.
    #[derive(Default)]
    struct FakeEngine {
        asked: Rc<RefCell<Vec<String>>>,
        fails_to_start: bool,
        /// What each tick has to tell, first tick first.
        tells: VecDeque<Event>,
        /// What it says of the recording's frames, one answer a question.
        frames: Vec<Option<u64>>,
        fails_to_rebuild: bool,
        /// The graphics device was lost and nobody asked yet.
        lost_its_device: bool,
        /// The encoders it says the last start could not start.
        failed: Vec<(String, String)>,
        /// The picture a screenshot gets; none is an engine with no picture.
        picture: Option<Picture>,
        /// The app's own sounds are being recorded.
        hears_the_app: bool,
        /// Its frame counters, if it keeps any.
        counts: Option<FrameCounts>,
    }

    impl Engine for FakeEngine {
        fn kind(&self) -> EngineKind {
            EngineKind::Obs
        }

        fn version(&self) -> String {
            "32.1.0".into()
        }

        fn start(&mut self, file: &Path, video: &VideoSettings) -> Result<Started, String> {
            let ways = video.attempts.len();
            self.asked
                .borrow_mut()
                .push(format!("start {} in {ways} ways", file.display()));
            if self.fails_to_start {
                return Err("no encoder would start".into());
            }
            Ok(Started {
                encoder: "obs_nvenc_h264_tex".into(),
                hardware: true,
                hdr: video.attempts.first().is_some_and(|attempt| attempt.hdr),
            })
        }

        fn failed_encoders(&mut self) -> Vec<(String, String)> {
            std::mem::take(&mut self.failed)
        }

        fn stop(&mut self) -> Result<(), String> {
            self.asked.borrow_mut().push("stop".into());
            Ok(())
        }

        fn encoders(&mut self) -> Vec<String> {
            vec!["obs_nvenc_h264_tex".into(), "obs_x264".into()]
        }

        fn frames(&mut self) -> Option<u64> {
            self.frames.remove(0)
        }

        fn follow(&mut self, game: Option<FollowedGame>) {
            self.asked.borrow_mut().push(match game {
                Some(game) => format!("follow {}", game.process),
                None => "follow nothing".into(),
            });
        }

        fn tick(&mut self) -> Vec<Event> {
            self.tells.pop_front().into_iter().collect()
        }

        fn frame_counts(&mut self) -> Option<FrameCounts> {
            self.counts
        }

        fn sound(&mut self, sound: SoundSettings, game: Option<String>) {
            let muted = sound.rows.iter().filter(|row| row.muted).count();
            self.asked
                .borrow_mut()
                .push(format!("sound for {game:?}, {muted} muted"));
        }

        fn rebuild(&mut self) -> Result<(), String> {
            self.asked.borrow_mut().push("rebuild".into());
            match self.fails_to_rebuild {
                true => Err("the video would not reset".into()),
                false => Ok(()),
            }
        }

        fn device_lost(&mut self) -> bool {
            std::mem::take(&mut self.lost_its_device)
        }

        fn choose_apps(&mut self, apps: Vec<String>) {
            self.asked
                .borrow_mut()
                .push(format!("choose {}", apps.join(", ")));
        }

        fn pause(&mut self, paused: bool) -> Result<(), String> {
            self.asked.borrow_mut().push(format!("pause {paused}"));
            Ok(())
        }

        fn picture(&mut self) -> Result<Picture, String> {
            self.asked.borrow_mut().push("picture".into());
            self.picture.clone().ok_or("there is no picture".into())
        }

        fn hears_the_app(&self) -> bool {
            self.hears_the_app
        }
    }

    fn start(file: &str) -> Command {
        Command::Start {
            file: file.into(),
            video: VideoSettings::default(),
        }
    }

    /// Serves `commands` with `engine` and returns what was said back.
    fn served(engine: FakeEngine, commands: &[Command]) -> Vec<Event> {
        served_script(engine, Script::of(commands))
    }

    fn served_script(engine: FakeEngine, script: Script) -> Vec<Event> {
        let mut output = Vec::new();
        serve(|| Ok(engine), script, &mut output);
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| protocol::decode(line).expect("every line is an event"))
            .collect()
    }

    fn ready() -> Event {
        Event::Ready {
            engine: EngineKind::Obs,
            version: "32.1.0".into(),
            encoders: vec!["obs_nvenc_h264_tex".into(), "obs_x264".into()],
        }
    }

    #[test]
    fn a_start_and_a_stop_are_each_answered() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[start("a.mp4"), Command::Stop]);

        assert_eq!(
            events,
            [
                ready(),
                Event::Started {
                    file: "a.mp4".into(),
                    encoder: "obs_nvenc_h264_tex".into(),
                    hardware: true,
                    hdr: false,
                },
                Event::Stopped {
                    file: "a.mp4".into()
                },
            ]
        );
        assert_eq!(*asked.borrow(), ["start a.mp4 in 0 ways", "stop"]);
    }

    #[test]
    fn progress_is_the_engine_s_frames_while_recording_and_none_otherwise() {
        let engine = FakeEngine {
            frames: vec![Some(0), Some(61), None],
            ..FakeEngine::default()
        };
        let ask = Command::Progress;

        let events = served(
            engine,
            &[
                ask.clone(),
                start("a.mp4"),
                ask.clone(),
                ask.clone(),
                ask.clone(),
                Command::Stop,
                ask,
            ],
        );

        let frames: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Progress { frames } => Some(*frames),
                _ => None,
            })
            .collect();
        assert_eq!(frames, [Some(0), Some(0), Some(61), None, Some(0)]);
    }

    #[test]
    fn a_rebuild_finishes_the_recording_first_and_the_next_start_works() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[start("a.mp4"), Command::Rebuild, start("b.mp4")]);

        assert_eq!(
            events[2..],
            [
                Event::Stopped {
                    file: "a.mp4".into()
                },
                Event::Rebuilt,
                Event::Started {
                    file: "b.mp4".into(),
                    encoder: "obs_nvenc_h264_tex".into(),
                    hardware: true,
                    hdr: false,
                },
            ]
        );
        assert_eq!(
            asked.borrow()[..3],
            ["start a.mp4 in 0 ways", "stop", "rebuild"]
        );
    }

    #[test]
    fn a_rebuild_with_nothing_recording_only_rebuilds() {
        let events = served(FakeEngine::default(), &[Command::Rebuild]);

        assert_eq!(events[1..], [Event::Rebuilt]);
    }

    #[test]
    fn a_rebuild_that_fails_says_why() {
        let engine = FakeEngine {
            fails_to_rebuild: true,
            ..FakeEngine::default()
        };

        let events = served(engine, &[Command::Rebuild]);

        assert_eq!(
            events[1..],
            [Event::RebuildFailed {
                reason: "the video would not reset".into()
            }]
        );
    }

    #[test]
    fn a_lost_graphics_device_is_told_once() {
        let engine = FakeEngine {
            lost_its_device: true,
            ..FakeEngine::default()
        };
        let ask = Command::Progress;

        let events = served(engine, &[ask.clone(), ask]);

        assert_eq!(
            events[1..],
            [
                Event::Progress { frames: Some(0) },
                Event::DeviceLost,
                Event::Progress { frames: Some(0) },
            ]
        );
    }

    #[test]
    fn an_engine_that_does_not_come_up_says_so_and_ends() {
        let mut output = Vec::new();

        serve(
            || Err::<FakeEngine, _>("obs.dll is missing".into()),
            Script::of(&[start("a.mp4")]),
            &mut output,
        );

        assert_eq!(
            String::from_utf8(output).unwrap(),
            "{\"event\":\"engine_failed\",\"reason\":\"obs.dll is missing\"}\n"
        );
    }

    #[test]
    fn a_failed_start_is_reported_and_a_later_one_may_succeed() {
        let engine = FakeEngine {
            fails_to_start: true,
            ..FakeEngine::default()
        };

        let events = served(engine, &[start("a.mp4"), Command::Stop]);

        assert_eq!(
            events[1..],
            [
                Event::StartFailed {
                    reason: "no encoder would start".into()
                },
                Event::StopFailed {
                    reason: "nothing is recording".into()
                },
            ]
        );
    }

    #[test]
    fn encoders_that_would_not_start_are_named_before_the_start_s_answer() {
        let failed = vec![("obs_nvenc_hevc_tex".to_string(), "no session".to_string())];
        let named = Event::EncoderFailed {
            encoder: "obs_nvenc_hevc_tex".into(),
            reason: "no session".into(),
        };
        let engine = FakeEngine {
            failed: failed.clone(),
            ..FakeEngine::default()
        };

        let events = served(engine, &[start("a.mp4")]);

        assert_eq!(events[1], named);
        assert!(matches!(events[2], Event::Started { .. }), "{events:?}");

        // And when nothing started at all.
        let engine = FakeEngine {
            failed,
            fails_to_start: true,
            ..FakeEngine::default()
        };

        let events = served(engine, &[start("a.mp4")]);

        assert_eq!(events[1], named);
        assert!(matches!(events[2], Event::StartFailed { .. }), "{events:?}");
    }

    #[test]
    fn the_ways_to_record_reach_the_engine() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();
        let ways = recorder_core::encoders::plan(
            &recorder_core::quality::Quality::default(),
            recorder_core::quality::Screen::ASSUMED,
            &["obs_nvenc_h264_tex".to_string(), "obs_x264".to_string()],
            |_| false,
        );

        served(
            engine,
            &[Command::Start {
                file: "a.mp4".into(),
                video: VideoSettings {
                    attempts: ways,
                    lighter: false,
                },
            }],
        );

        assert_eq!(asked.borrow()[0], "start a.mp4 in 3 ways");
    }

    #[test]
    fn a_second_start_does_not_disturb_the_recording() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[start("a.mp4"), start("b.mp4"), Command::Stop]);

        assert_eq!(
            events[2..],
            [
                Event::StartFailed {
                    reason: "a recording is already running".into()
                },
                Event::Stopped {
                    file: "a.mp4".into()
                },
            ]
        );
        assert_eq!(*asked.borrow(), ["start a.mp4 in 0 ways", "stop"]);
    }

    #[test]
    fn the_recording_is_finished_when_the_app_goes_away() {
        // The input ends with no stop: the app died or closed the pipe.
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        served(engine, &[start("a.mp4")]);

        assert_eq!(*asked.borrow(), ["start a.mp4 in 0 ways", "stop"]);
    }

    #[test]
    fn a_shutdown_finishes_the_recording_and_ignores_what_follows() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[start("a.mp4"), Command::Shutdown, start("b.mp4")]);

        assert_eq!(events.len(), 2);
        assert_eq!(*asked.borrow(), ["start a.mp4 in 0 ways", "stop"]);
    }

    #[test]
    fn a_line_that_is_no_command_is_skipped() {
        let mut output = Vec::new();
        let input = format!("hello\n{}", protocol::encode(&Command::Stop));

        serve(
            || Ok(FakeEngine::default()),
            lines(Cursor::new(input)),
            &mut output,
        );

        assert_eq!(String::from_utf8(output).unwrap().lines().count(), 2);
    }

    #[test]
    fn the_engine_is_told_which_game_to_capture() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();
        let game = FollowedGame {
            process: "deadlock.exe".into(),
            sure: true,
        };

        let events = served(
            engine,
            &[
                Command::Follow { game: Some(game) },
                Command::Follow { game: None },
            ],
        );

        assert_eq!(*asked.borrow(), ["follow deadlock.exe", "follow nothing"]);
        // Not answered.
        assert_eq!(events, [ready()]);
    }

    #[test]
    fn the_engine_is_told_the_chosen_apps() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();
        let apps = |apps: &[&str]| Command::Apps {
            apps: apps.iter().map(|app| app.to_string()).collect(),
        };

        let events = served(engine, &[apps(&["notepad.exe", "Code.exe"]), apps(&[])]);

        assert_eq!(*asked.borrow(), ["choose notepad.exe, Code.exe", "choose "]);
        // Not answered.
        assert_eq!(events, [ready()]);
    }

    #[test]
    fn what_the_engine_has_to_tell_is_said_between_commands() {
        let capture = |reason: &str| Event::Capture {
            capture: protocol::Capture::Screen,
            reason: reason.into(),
            gave_up: false,
        };
        let engine = FakeEngine {
            tells: [
                capture("the game is not in front"),
                capture("no game is followed"),
            ]
            .into(),
            ..FakeEngine::default()
        };
        let script = Script([Next::Quiet, Next::Quiet, Next::Quiet].into());

        let events = served_script(engine, script);

        assert_eq!(
            events[1..],
            [
                capture("the game is not in front"),
                capture("no game is followed")
            ]
        );
    }
    #[test]
    fn a_recording_is_paused_and_resumed_and_nothing_else_is() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();
        let pause = |paused| Command::Pause { paused };

        let events = served(
            engine,
            &[
                pause(true),
                start("a.mp4"),
                pause(true),
                pause(false),
                Command::Stop,
            ],
        );

        assert_eq!(
            events[1],
            Event::PauseFailed {
                reason: "nothing is recording".into()
            }
        );
        assert_eq!(events[3], Event::Paused { paused: true });
        assert_eq!(events[4], Event::Paused { paused: false });
        assert_eq!(
            *asked.borrow(),
            ["start a.mp4 in 0 ways", "pause true", "pause false", "stop"]
        );
    }

    #[test]
    fn the_engine_is_given_the_sound_rows_while_it_records() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();
        let mut sound = SoundSettings::default();
        sound.rows[1].muted = true;

        let events = served(
            engine,
            &[
                start("a.mp4"),
                Command::Sound {
                    sound,
                    game: Some("deadlock.exe".into()),
                },
                Command::Stop,
            ],
        );

        assert_eq!(
            *asked.borrow(),
            [
                "start a.mp4 in 0 ways",
                "sound for Some(\"deadlock.exe\"), 1 muted",
                "stop"
            ]
        );
        // Not answered, and the recording went on.
        assert_eq!(events.len(), 3);
    }

    // Screenshots (#83).

    /// Three pixels by two: red, green, blue over black, white, grey.
    fn six_pixels() -> Picture {
        Picture {
            width: 3,
            height: 2,
            rgb: vec![
                255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 128, 128, 128,
            ],
        }
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_screenshot_is_the_engine_s_picture_as_a_png_at_its_own_size() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("shot.png");
        let engine = FakeEngine {
            picture: Some(six_pixels()),
            ..FakeEngine::default()
        };

        let events = served(engine, &[Command::Screenshot { file: file.clone() }]);

        assert_eq!(
            events[1..],
            [Event::Screenshot {
                file: file.clone(),
                silent: false
            }]
        );
        let png = std::fs::read(&file).unwrap();
        assert_eq!(png[..8], [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(screenshot::read(&file).unwrap(), six_pixels());
        // Nothing is left of the name it was written under.
        assert_eq!(names_in(folder.path()), ["shot.png"]);
    }

    #[test]
    fn a_screenshot_is_taken_while_nothing_records_and_while_something_does() {
        let folder = tempfile::tempdir().unwrap();
        let shot = |name: &str| Command::Screenshot {
            file: folder.path().join(name),
        };
        let engine = FakeEngine {
            picture: Some(six_pixels()),
            ..FakeEngine::default()
        };
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[shot("a.png"), start("a.mp4"), shot("b.png"), Command::Stop],
        );

        assert_eq!(names_in(folder.path()), ["a.png", "b.png"]);
        // The recording went on around the second one.
        assert_eq!(
            *asked.borrow(),
            ["picture", "start a.mp4 in 0 ways", "picture", "stop"]
        );
        assert_eq!(events.len(), 5);
    }

    #[test]
    fn a_screenshot_with_no_picture_fails_and_leaves_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("shot.png");

        let events = served(
            FakeEngine::default(),
            &[Command::Screenshot { file: file.clone() }],
        );

        assert_eq!(
            events[1..],
            [Event::ScreenshotFailed {
                file,
                reason: "there is no picture".into()
            }]
        );
        assert_eq!(names_in(folder.path()), [] as [&str; 0]);
    }

    #[test]
    fn a_screenshot_never_replaces_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("shot.png");
        std::fs::write(&file, b"mine").unwrap();
        let engine = FakeEngine {
            picture: Some(six_pixels()),
            ..FakeEngine::default()
        };

        let events = served(engine, &[Command::Screenshot { file: file.clone() }]);

        assert!(matches!(&events[1], Event::ScreenshotFailed { .. }));
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        assert_eq!(names_in(folder.path()), ["shot.png"]);
    }

    #[test]
    fn a_screenshot_says_when_the_shutter_sound_would_be_recorded() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("shot.png");
        let engine = FakeEngine {
            picture: Some(six_pixels()),
            hears_the_app: true,
            ..FakeEngine::default()
        };

        let events = served(engine, &[Command::Screenshot { file: file.clone() }]);

        assert_eq!(events[1..], [Event::Screenshot { file, silent: true }]);
    }

    // Recording lighter (#85).

    #[test]
    fn frame_counts_follow_progress_only_while_recording() {
        let counts = FrameCounts {
            rendered: 600,
            lagged: 90,
            encoded: 600,
            skipped: 4,
        };
        let engine = FakeEngine {
            frames: vec![Some(61)],
            counts: Some(counts),
            ..FakeEngine::default()
        };
        let ask = Command::Progress;

        let events = served(
            engine,
            &[ask.clone(), start("a.mp4"), ask.clone(), Command::Stop, ask],
        );

        let after_ready: Vec<&Event> = events
            .iter()
            .filter(|event| matches!(event, Event::Progress { .. } | Event::FrameCounts { .. }))
            .collect();
        assert_eq!(
            after_ready,
            [
                &Event::Progress { frames: Some(0) },
                &Event::Progress { frames: Some(61) },
                &Event::FrameCounts { counts },
                &Event::Progress { frames: Some(0) },
            ]
        );
    }

    #[test]
    fn an_engine_that_keeps_no_counters_sends_none() {
        let engine = FakeEngine {
            frames: vec![Some(61)],
            ..FakeEngine::default()
        };

        let events = served(engine, &[start("a.mp4"), Command::Progress]);

        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::FrameCounts { .. }))
        );
    }

    // HDR recordings (#88).
    #[test]
    fn a_start_s_answer_says_whether_the_recording_is_hdr() {
        let hdr = Command::Start {
            file: "a.mp4".into(),
            video: VideoSettings {
                attempts: vec![protocol::Attempt {
                    encoder: "obs_nvenc_hevc_tex".into(),
                    height: 1440,
                    frames_per_second: 60,
                    quality: 30,
                    top_kbps: 28_750,
                    b_frames: 2,
                    hdr: true,
                }],
                ..VideoSettings::default()
            },
        };

        let events = served(FakeEngine::default(), &[hdr]);

        assert!(
            matches!(events[1], Event::Started { hdr: true, .. }),
            "{events:?}"
        );
    }
}
