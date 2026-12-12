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
//! - `ring` keeps instant replay's ring file (#82) for either engine:
//!   its key, the file and the thread that writes it. `capture`'s
//!   `ring_output` is the OBS output that feeds it.
//!
//! Instant replay is kept by the engine too. [`serve`] sees to it that one
//! is kept at a time, that one clip is written at a time, that a clip being
//! written is waited for before what it is written from is dropped, and
//! that a rebuild drops instant replay first.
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
// Instant replay on disk (#82).
pub mod ring;
pub mod screenshot;
pub mod sound;
pub mod stand_in;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use recorder_core::recorder_process::protocol::{
    self, Command, EngineKind, Event, FollowedGame, FrameCounts, ReplayKeep, VideoSettings,
};
use recorder_core::sound::SoundSettings;

pub use crate::screenshot::Picture;

/// How often an engine is given a moment of its own, commands or not. The
/// capture rules count in tenths of seconds, so a few times a second.
pub const TICK: Duration = Duration::from_millis(250);
/// How long a clip being written is waited for before what it is written
/// from is dropped, or the process ends.
const CLIP_WAIT: Duration = Duration::from_secs(120);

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

    // Instant replay (#81).
    /// Keeps the last minutes of encoded video and sound in memory from now
    /// on, with the encode of the recording in progress if there is one.
    /// Returns once it keeps. Only called while none is kept.
    fn keep_replay(&mut self, _keep: &ReplayKeep) -> Result<(), String> {
        Err("this engine keeps no instant replay".into())
    }
    /// Stops keeping and drops what was kept. Only called while no clip is
    /// being written.
    fn drop_replay(&mut self) {}
    /// How many encoded pictures instant replay took so far. `None` when
    /// the engine cannot tell.
    fn replay_frames(&mut self) -> Option<u64> {
        None
    }
    /// Why instant replay ended by itself, if it did since this was last
    /// asked.
    fn replay_ended(&mut self) -> Option<String> {
        None
    }
    /// Begins writing what instant replay holds into `file`, all of it or
    /// with `quick` what the shorter save keeps, and returns at once.
    fn save_replay(&mut self, _file: &Path, _quick: bool) -> Result<(), String> {
        Err("this engine keeps no instant replay".into())
    }
    /// How the clip being written went, once it is over.
    fn saved_replay(&mut self) -> Option<Result<(), String>> {
        None
    }

    // Instant replay on disk (#82).
    /// Why the ring file instant replay was to be kept in cannot be used,
    /// if that is so since this was last asked: it could not be made, a
    /// write failed, or writing fell too far behind. Asked right after
    /// `keep_replay` and at every tick. An engine that was asked for a
    /// ring and keeps none must say so here.
    fn ring_failed(&mut self) -> Option<String> {
        Some("this engine keeps no ring file".into())
    }
    /// Seals everything instant replay took so far into its ring file.
    fn seal_replay(&mut self) -> Result<(), String> {
        Err("this engine keeps no ring file".into())
    }
    /// The process is ending without having been told to stop keeping:
    /// the ring file and its key stay on disk when instant replay is
    /// dropped next, so that the app can recover a clip from them.
    fn leave_ring(&mut self) {}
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
    let mut replay = Replay::default();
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
            replay.look(&mut engine).into_iter().for_each(&mut say);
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
                // game while nothing is encoded, neither a recording nor
                // instant replay.
                if (recording.is_some() || replay.keeping.is_some())
                    && let Some(counts) = engine.frame_counts()
                {
                    say(Event::FrameCounts { counts });
                }
                // Instant replay (#81).
                if replay.keeping.is_some() {
                    say(Event::ReplayProgress {
                        frames: engine.replay_frames(),
                    });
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
                // The capture cannot be built again around what is kept.
                replay
                    .drop(&mut engine, "the capture is built again")
                    .into_iter()
                    .for_each(&mut say);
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
            // Instant replay (#81).
            Command::Replay { keep: None } => {
                let mut said = replay.drop(&mut engine, "stopped");
                if !matches!(said.last(), Some(Event::ReplayEnded { .. })) {
                    said.push(Event::ReplayEnded {
                        reason: "stopped".into(),
                    });
                }
                said.into_iter().for_each(&mut say);
            }
            Command::Replay { keep: Some(keep) } => {
                replay
                    .keep(&mut engine, keep)
                    .into_iter()
                    .for_each(&mut say);
            }
            Command::SaveReplay { file, quick } => {
                if let Err(reason) = replay.save(&mut engine, file, quick) {
                    say(Event::ReplaySaveFailed { reason });
                }
            }
            // Look back (#89).
            Command::AppSound => say(Event::AppSound {
                recorded: engine.hears_the_app(),
            }),
            // Instant replay on disk (#82).
            Command::SealReplay => say(replay.seal(&mut engine)),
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
    // Instant replay on disk (#82): nobody said to stop keeping, so what
    // the ring holds is left for the app to recover.
    if replay.in_a_ring() {
        engine.leave_ring();
    }
    // A clip being written is finished first.
    replay
        .drop(&mut engine, "the recorder process is ending")
        .into_iter()
        .for_each(&mut say);
}

// Instant replay (#81).
/// What the process keeps for instant replay, and the clip it is writing.
#[derive(Default)]
struct Replay {
    keeping: Option<ReplayKeep>,
    /// The clip being written.
    saving: Option<PathBuf>,
}

impl Replay {
    /// Keeps `keep` from now on. One already kept the same way goes on;
    /// one kept another way is dropped first.
    fn keep<E: Engine>(&mut self, engine: &mut E, keep: ReplayKeep) -> Vec<Event> {
        if self.keeping.as_ref() == Some(&keep) {
            return vec![Event::ReplayStarted];
        }
        // Dropped without a word: what follows says how it went on.
        let mut said = self.drop(engine, "started afresh");
        said.retain(|event| !matches!(event, Event::ReplayEnded { .. }));
        said.push(match engine.keep_replay(&keep) {
            // On disk (#82): a ring that could not be made is no start.
            Ok(())
                if keep.ring.is_some()
                    && let Some(reason) = engine.ring_failed() =>
            {
                engine.drop_replay();
                Event::ReplayRingFailed { reason }
            }
            Ok(()) => {
                self.keeping = Some(keep);
                Event::ReplayStarted
            }
            Err(reason) => Event::ReplayEnded { reason },
        });
        said
    }

    // Instant replay on disk (#82).
    /// Whether instant replay is kept in a ring file.
    fn in_a_ring(&self) -> bool {
        self.keeping
            .as_ref()
            .is_some_and(|keep| keep.ring.is_some())
    }

    /// Seals the ring for a save the app reads out of it. A ring that
    /// cannot be sealed has failed.
    fn seal<E: Engine>(&mut self, engine: &mut E) -> Event {
        if !self.in_a_ring() {
            return Event::ReplaySaveFailed {
                reason: "instant replay is not kept in a ring file".into(),
            };
        }
        match engine.seal_replay() {
            Ok(()) => Event::ReplaySealed,
            Err(reason) => self.ring_failed(engine, reason),
        }
    }

    /// Stops keeping in a ring that failed, and says so.
    fn ring_failed<E: Engine>(&mut self, engine: &mut E, reason: String) -> Event {
        self.keeping = None;
        engine.drop_replay();
        Event::ReplayRingFailed { reason }
    }

    /// Stops keeping, once a clip being written is whole. Says how that
    /// clip went, and that instant replay ended if one was kept.
    fn drop<E: Engine>(&mut self, engine: &mut E, reason: &str) -> Vec<Event> {
        let waited = Instant::now();
        let mut said = Vec::new();
        while self.saving.is_some() {
            said.extend(self.look_at_the_clip(engine));
            if waited.elapsed() >= CLIP_WAIT {
                self.saving = None;
                said.push(Event::ReplaySaveFailed {
                    reason: format!("the clip was not written within {} s", CLIP_WAIT.as_secs()),
                });
            } else if self.saving.is_some() {
                thread::sleep(Duration::from_millis(20));
            }
        }
        if self.keeping.take().is_some() {
            engine.drop_replay();
            said.push(Event::ReplayEnded {
                reason: reason.into(),
            });
        }
        said
    }

    fn save<E: Engine>(
        &mut self,
        engine: &mut E,
        file: PathBuf,
        quick: bool,
    ) -> Result<(), String> {
        let Some(keep) = &self.keeping else {
            return Err("instant replay is not running".into());
        };
        if self.saving.is_some() {
            return Err("still saving the previous clip".into());
        }
        // On disk (#82): the app reads a clip out of the ring itself.
        if keep.ring.is_some() {
            return Err("instant replay is kept in a ring file".into());
        }
        if quick && keep.quick.is_none() {
            return Err("the shorter save is not kept".into());
        }
        if file.exists() {
            return Err(format!("{} exists already", file.display()));
        }
        engine.save_replay(&file, quick)?;
        self.saving = Some(file);
        Ok(())
    }

    /// What there is to tell at a tick: a clip that is whole or failed, and
    /// instant replay that ended by itself.
    fn look<E: Engine>(&mut self, engine: &mut E) -> Vec<Event> {
        let mut said: Vec<Event> = self.look_at_the_clip(engine).into_iter().collect();
        if self.keeping.is_some()
            && self.saving.is_none()
            && let Some(reason) = engine.replay_ended()
        {
            self.keeping = None;
            engine.drop_replay();
            said.push(Event::ReplayEnded { reason });
        }
        // On disk (#82).
        if self.in_a_ring()
            && let Some(reason) = engine.ring_failed()
        {
            said.push(self.ring_failed(engine, reason));
        }
        said
    }

    fn look_at_the_clip<E: Engine>(&mut self, engine: &mut E) -> Option<Event> {
        self.saving.as_ref()?;
        let saved = engine.saved_replay()?;
        let file = self.saving.take()?;
        Some(match saved {
            Ok(()) => Event::ReplaySaved { file },
            Err(reason) => Event::ReplaySaveFailed { reason },
        })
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
        replay_fails: bool,
        /// How many times it is asked about a clip before it is whole.
        clip_takes: u32,
        clip_fails: bool,
        /// A clip is being written.
        writing: bool,
        /// Why instant replay ended by itself, until asked.
        replay_ended: Option<String>,
        /// Why its ring file cannot be used, until asked (#82).
        ring_failed: Option<String>,
        seal_fails: bool,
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

        fn ring_failed(&mut self) -> Option<String> {
            self.ring_failed.take()
        }

        fn seal_replay(&mut self) -> Result<(), String> {
            self.asked.borrow_mut().push("seal".into());
            match self.seal_fails {
                true => Err("the ring file was not written in time".into()),
                false => Ok(()),
            }
        }

        fn leave_ring(&mut self) {
            self.asked.borrow_mut().push("leave the ring".into());
        }

        fn keep_replay(&mut self, keep: &ReplayKeep) -> Result<(), String> {
            if let Some(ring) = &keep.ring {
                self.asked.borrow_mut().push(format!(
                    "keep {} s in a ring of {} MB",
                    keep.full.seconds, ring.megabytes
                ));
                return Ok(());
            }
            self.asked.borrow_mut().push(format!(
                "keep {} s in {} MB",
                keep.full.seconds, keep.full.megabytes
            ));
            match self.replay_fails {
                true => Err("no encoder would start".into()),
                false => Ok(()),
            }
        }

        fn drop_replay(&mut self) {
            self.asked.borrow_mut().push("drop".into());
        }

        fn replay_frames(&mut self) -> Option<u64> {
            Some(90)
        }

        fn replay_ended(&mut self) -> Option<String> {
            self.replay_ended.take()
        }

        fn save_replay(&mut self, file: &Path, quick: bool) -> Result<(), String> {
            let which = if quick { "the shorter clip" } else { "a clip" };
            self.asked
                .borrow_mut()
                .push(format!("save {which} to {}", file.display()));
            self.writing = true;
            Ok(())
        }

        fn saved_replay(&mut self) -> Option<Result<(), String>> {
            if !self.writing {
                return None;
            }
            if self.clip_takes > 0 {
                self.clip_takes -= 1;
                return None;
            }
            self.writing = false;
            Some(match self.clip_fails {
                true => Err("the muxer would not start".into()),
                false => Ok(()),
            })
        }
    }

    fn keep(seconds: u32, quick: Option<u32>) -> Command {
        let kept = |seconds| protocol::Kept {
            seconds,
            megabytes: 800,
        };
        Command::Replay {
            keep: Some(ReplayKeep {
                full: kept(seconds),
                quick: quick.map(kept),
                video: VideoSettings::default(),
                ring: None,
            }),
        }
    }

    /// Instant replay asked for in a ring file (#82).
    fn keep_in_a_ring(seconds: u32) -> Command {
        let Command::Replay {
            keep: Some(mut keep),
        } = keep(seconds, None)
        else {
            unreachable!()
        };
        keep.ring = Some(protocol::RingAsk {
            file: "replay-1.ring".into(),
            megabytes: 2011,
        });
        Command::Replay { keep: Some(keep) }
    }

    fn ring_failed(reason: &str) -> Event {
        Event::ReplayRingFailed {
            reason: reason.into(),
        }
    }

    fn save(file: &str, quick: bool) -> Command {
        Command::SaveReplay {
            file: file.into(),
            quick,
        }
    }

    fn ended(reason: &str) -> Event {
        Event::ReplayEnded {
            reason: reason.into(),
        }
    }

    fn save_failed(reason: &str) -> Event {
        Event::ReplaySaveFailed {
            reason: reason.into(),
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
    fn frame_counts_follow_progress_only_while_something_is_encoded() {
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
    fn frame_counts_follow_progress_while_instant_replay_alone_is_kept() {
        let counts = FrameCounts {
            rendered: 600,
            lagged: 90,
            encoded: 600,
            skipped: 4,
        };
        let engine = FakeEngine {
            counts: Some(counts),
            ..FakeEngine::default()
        };
        let ask = Command::Progress;

        let events = served(
            engine,
            &[
                ask.clone(),
                keep(300, None),
                ask.clone(),
                Command::Replay { keep: None },
                ask,
            ],
        );

        let counted = events
            .iter()
            .filter(|event| matches!(event, Event::FrameCounts { .. }))
            .count();
        assert_eq!(counted, 1);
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

    // Instant replay (#81).

    #[test]
    fn instant_replay_is_kept_and_dropped_and_each_is_answered() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[keep(300, None), Command::Replay { keep: None }]);

        assert_eq!(events[1..], [Event::ReplayStarted, ended("stopped")]);
        assert_eq!(*asked.borrow(), ["keep 300 s in 800 MB", "drop"]);
    }

    #[test]
    fn instant_replay_asked_for_again_the_same_way_goes_on() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[keep(300, None), keep(300, None), Command::Shutdown],
        );

        assert_eq!(events[1..3], [Event::ReplayStarted, Event::ReplayStarted]);
        assert_eq!(asked.borrow()[..1], ["keep 300 s in 800 MB"]);
        assert_eq!(asked.borrow().len(), 2);
    }

    #[test]
    fn another_length_starts_instant_replay_afresh() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[keep(300, None), keep(600, None), Command::Shutdown],
        );

        assert_eq!(events[1..3], [Event::ReplayStarted, Event::ReplayStarted]);
        assert_eq!(
            asked.borrow()[..3],
            ["keep 300 s in 800 MB", "drop", "keep 600 s in 800 MB"]
        );
    }

    #[test]
    fn instant_replay_that_does_not_start_says_why_and_saves_nothing() {
        let engine = FakeEngine {
            replay_fails: true,
            ..FakeEngine::default()
        };

        let events = served(engine, &[keep(300, None), save("clip.mp4", false)]);

        assert_eq!(
            events[1..],
            [
                ended("no encoder would start"),
                save_failed("instant replay is not running"),
            ]
        );
    }

    #[test]
    fn stopping_instant_replay_that_is_not_kept_is_still_answered() {
        let events = served(FakeEngine::default(), &[Command::Replay { keep: None }]);

        assert_eq!(events[1..], [ended("stopped")]);
    }

    #[test]
    fn a_clip_is_answered_once_it_is_whole() {
        let engine = FakeEngine {
            clip_takes: 2,
            ..FakeEngine::default()
        };
        let asked = engine.asked.clone();
        let mut script = Script::of(&[keep(300, None), save("clip.mp4", false)]);
        script.0.extend([Next::Quiet, Next::Quiet, Next::Quiet]);
        script
            .0
            .push_back(Next::Line(protocol::encode(&Command::Shutdown)));

        let events = served_script(engine, script);

        assert_eq!(
            events[1..3],
            [
                Event::ReplayStarted,
                Event::ReplaySaved {
                    file: "clip.mp4".into()
                },
            ]
        );
        assert_eq!(asked.borrow()[1], "save a clip to clip.mp4");
    }

    #[test]
    fn a_clip_that_fails_says_why() {
        let engine = FakeEngine {
            clip_fails: true,
            ..FakeEngine::default()
        };
        let mut script = Script::of(&[keep(300, None), save("clip.mp4", false)]);
        script.0.push_back(Next::Quiet);

        let events = served_script(engine, script);

        assert_eq!(events[2], save_failed("the muxer would not start"));
    }

    #[test]
    fn one_clip_is_written_at_a_time() {
        let engine = FakeEngine {
            clip_takes: 1,
            ..FakeEngine::default()
        };
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[
                keep(300, None),
                save("a.mp4", false),
                save("b.mp4", false),
                Command::Shutdown,
            ],
        );

        assert_eq!(events[2], save_failed("still saving the previous clip"));
        let saves = asked
            .borrow()
            .iter()
            .filter(|a| a.starts_with("save"))
            .count();
        assert_eq!(saves, 1);
    }

    #[test]
    fn the_shorter_clip_needs_the_shorter_save_to_be_kept() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[
                keep(300, None),
                save("a.mp4", true),
                keep(300, Some(30)),
                save("b.mp4", true),
                Command::Shutdown,
            ],
        );

        assert_eq!(events[2], save_failed("the shorter save is not kept"));
        assert!(
            asked
                .borrow()
                .contains(&"save the shorter clip to b.mp4".to_string())
        );
    }

    #[test]
    fn a_clip_being_written_is_whole_before_instant_replay_is_dropped() {
        let engine = FakeEngine {
            clip_takes: 3,
            ..FakeEngine::default()
        };
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[
                keep(300, None),
                save("clip.mp4", false),
                Command::Replay { keep: None },
            ],
        );

        assert_eq!(
            events[2..],
            [
                Event::ReplaySaved {
                    file: "clip.mp4".into()
                },
                ended("stopped"),
            ]
        );
        assert_eq!(asked.borrow().last().unwrap(), "drop");
    }

    #[test]
    fn a_clip_being_written_is_whole_before_the_process_ends() {
        let engine = FakeEngine {
            clip_takes: 3,
            ..FakeEngine::default()
        };

        // The input ends: the app is gone.
        let events = served(engine, &[keep(300, None), save("clip.mp4", false)]);

        assert_eq!(
            events[2],
            Event::ReplaySaved {
                file: "clip.mp4".into()
            }
        );
    }

    #[test]
    fn progress_tells_of_instant_replay_s_pictures_while_one_is_kept() {
        let ask = Command::Progress;

        let events = served(
            FakeEngine::default(),
            &[
                ask.clone(),
                keep(300, None),
                ask.clone(),
                Command::Replay { keep: None },
                ask,
            ],
        );

        assert_eq!(
            events[1..],
            [
                Event::Progress { frames: Some(0) },
                Event::ReplayStarted,
                Event::Progress { frames: Some(0) },
                Event::ReplayProgress { frames: Some(90) },
                ended("stopped"),
                Event::Progress { frames: Some(0) },
            ]
        );
    }

    #[test]
    fn a_recording_starts_and_stops_beside_instant_replay() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(
            engine,
            &[
                keep(300, None),
                start("a.mp4"),
                Command::Stop,
                save("clip.mp4", false),
                Command::Shutdown,
            ],
        );

        assert!(matches!(events[2], Event::Started { .. }));
        assert!(matches!(events[3], Event::Stopped { .. }));
        assert_eq!(
            asked.borrow()[..4],
            [
                "keep 300 s in 800 MB",
                "start a.mp4 in 0 ways",
                "stop",
                "save a clip to clip.mp4"
            ]
        );
    }

    #[test]
    fn a_rebuild_drops_instant_replay_first() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[keep(300, None), start("a.mp4"), Command::Rebuild]);

        assert_eq!(
            events[3..],
            [
                Event::Stopped {
                    file: "a.mp4".into()
                },
                ended("the capture is built again"),
                Event::Rebuilt,
            ]
        );
        assert_eq!(asked.borrow()[2..], ["stop", "drop", "rebuild"]);
    }

    #[test]
    fn instant_replay_that_ends_by_itself_is_told() {
        let engine = FakeEngine {
            replay_ended: Some("the encoder gave up".into()),
            ..FakeEngine::default()
        };
        let mut script = Script::of(&[keep(300, None)]);
        script.0.push_back(Next::Quiet);
        script
            .0
            .push_back(Next::Line(protocol::encode(&save("clip.mp4", false))));

        let events = served_script(engine, script);

        assert_eq!(
            events[2..],
            [
                ended("the encoder gave up"),
                save_failed("instant replay is not running"),
            ]
        );
    }

    // Look back (#89).
    #[test]
    fn whether_the_app_s_own_sounds_are_recorded_is_answered_when_asked() {
        let quiet = served(FakeEngine::default(), &[Command::AppSound]);
        let heard = served(
            FakeEngine {
                hears_the_app: true,
                ..FakeEngine::default()
            },
            &[start("a.mp4"), Command::AppSound],
        );

        assert_eq!(quiet[1..], [Event::AppSound { recorded: false }]);
        assert_eq!(heard.last(), Some(&Event::AppSound { recorded: true }));
    }

    // Instant replay on disk (#82).

    #[test]
    fn instant_replay_is_kept_in_a_ring_and_sealed_for_a_save() {
        let engine = FakeEngine::default();
        let asked = engine.asked.clone();

        let events = served(engine, &[keep_in_a_ring(300), Command::SealReplay]);

        assert_eq!(events[1..3], [Event::ReplayStarted, Event::ReplaySealed]);
        assert_eq!(
            *asked.borrow(),
            [
                "keep 300 s in a ring of 2011 MB",
                "seal",
                "leave the ring",
                "drop"
            ]
        );
    }

    #[test]
    fn a_ring_that_cannot_be_made_is_said_in_place_of_a_start() {
        let engine = FakeEngine {
            ring_failed: Some("the ring file could not be made: the disk is full".into()),
            ..FakeEngine::default()
        };
        let asked = engine.asked.clone();

        let events = served(engine, &[keep_in_a_ring(300), Command::SealReplay]);

        assert_eq!(
            events[1..],
            [
                ring_failed("the ring file could not be made: the disk is full"),
                save_failed("instant replay is not kept in a ring file"),
            ]
        );
        // Nothing is kept, so nothing is left behind.
        assert_eq!(*asked.borrow(), ["keep 300 s in a ring of 2011 MB", "drop"]);
    }

    #[test]
    fn a_ring_that_fails_while_kept_is_told_at_the_next_tick() {
        let mut engine = FakeEngine::default();
        let mut replay = Replay::default();
        assert_eq!(
            replay.keep(
                &mut engine,
                match keep_in_a_ring(300) {
                    Command::Replay { keep: Some(keep) } => keep,
                    _ => unreachable!(),
                }
            ),
            [Event::ReplayStarted]
        );
        assert_eq!(replay.look(&mut engine), []);

        engine.ring_failed = Some("writing the ring file fell 512 MB behind".into());

        assert_eq!(
            replay.look(&mut engine),
            [ring_failed("writing the ring file fell 512 MB behind")]
        );
        assert!(replay.keeping.is_none());
        assert_eq!(engine.asked.borrow().last().unwrap(), "drop");
    }

    #[test]
    fn a_ring_that_cannot_be_sealed_has_failed() {
        let engine = FakeEngine {
            seal_fails: true,
            ..FakeEngine::default()
        };

        let events = served(engine, &[keep_in_a_ring(300), Command::SealReplay]);

        assert_eq!(
            events[1..],
            [
                Event::ReplayStarted,
                ring_failed("the ring file was not written in time"),
            ]
        );
        assert!(events.len() == 3, "nothing is kept at the end");
    }

    #[test]
    fn a_clip_is_not_written_by_the_process_out_of_a_ring() {
        let events = served(
            FakeEngine::default(),
            &[
                keep_in_a_ring(300),
                Command::SaveReplay {
                    file: "clip.mp4".into(),
                    quick: false,
                },
            ],
        );

        assert_eq!(
            events[2],
            save_failed("instant replay is kept in a ring file")
        );
    }

    #[test]
    fn instant_replay_in_memory_is_not_asked_about_a_ring() {
        // An engine that keeps no ring says so whenever asked; one kept in
        // memory must never hear of it.
        let engine = FakeEngine {
            ring_failed: Some("never asked".into()),
            ..FakeEngine::default()
        };

        let events = served(engine, &[keep(300, None), Command::Progress]);

        assert_eq!(events[1], Event::ReplayStarted);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::ReplayRingFailed { .. }))
        );
    }
}
