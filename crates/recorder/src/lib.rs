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
//! - `encoder` holds the rules for setting up a video encoder. Which one is
//!   tried, and in what order, is the app's plan.
//! - `obs_runtime` pins the OBS build that ships with the app.
//!
//! The process ends when it is told to shut down or its input closes, which
//! is what happens when the app dies. Either way a recording in progress is
//! stopped first, so its file is finished.

#[cfg(windows)]
pub mod capture;
pub mod encoder;
pub mod obs_runtime;
pub mod stand_in;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use recorder_core::recorder_process::protocol::{self, Command, EngineKind, Event, VideoSettings};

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
}

/// How a recording began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The engine's name for the video encoder in use.
    pub encoder: String,
    pub hardware: bool,
}

/// Runs the recorder process's side of the conversation: starts the engine,
/// says whether it came up, then answers each command on `commands` with an
/// event on `events` until told to shut down or `commands` ends.
pub fn serve<E: Engine>(
    engine: impl FnOnce() -> Result<E, String>,
    commands: impl BufRead,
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
    for line in commands.lines().map_while(Result::ok) {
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
            Command::Progress => say(Event::Progress {
                frames: match recording {
                    Some(_) => engine.frames(),
                    None => Some(0),
                },
            }),
            Command::Shutdown => break,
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
    use std::rc::Rc;

    use super::*;

    /// An engine that notes what it was asked and does as its knobs say.
    #[derive(Default)]
    struct FakeEngine {
        asked: Rc<RefCell<Vec<String>>>,
        fails_to_start: bool,
        /// What it says of the recording's frames, one answer a question.
        frames: Vec<Option<u64>>,
        /// The encoders it says the last start could not start.
        failed: Vec<(String, String)>,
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
    }

    fn start(file: &str) -> Command {
        Command::Start {
            file: file.into(),
            video: VideoSettings::default(),
        }
    }

    /// Serves `commands` with `engine` and returns what was said back.
    fn served(engine: FakeEngine, commands: &[Command]) -> Vec<Event> {
        let input: String = commands.iter().map(protocol::encode).collect();
        let mut output = Vec::new();
        serve(|| Ok(engine), input.as_bytes(), &mut output);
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
    fn an_engine_that_does_not_come_up_says_so_and_ends() {
        let mut output = Vec::new();

        serve(
            || Err::<FakeEngine, _>("obs.dll is missing".into()),
            protocol::encode(&start("a.mp4")).as_bytes(),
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
                video: VideoSettings { attempts: ways },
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

        serve(|| Ok(FakeEngine::default()), input.as_bytes(), &mut output);

        assert_eq!(String::from_utf8(output).unwrap().lines().count(), 2);
    }
}
