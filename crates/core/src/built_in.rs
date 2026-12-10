//! The built-in recorder: records with OBS's engine, which runs in the
//! recorder process (`recorder_process`, `docs/adr/0004`). This module is the
//! recorder interface over that process, and holds every rule about it that
//! needs no graphics: when the process is started again, when a recording
//! counts as started, and when one is stopped for the disk's sake.
//!
//! Rules it enforces:
//! - The recorder process runs for as long as the app does. One that ends
//!   is started again after 3 s, then 15 s, 1 minute, and every 5 minutes;
//!   one that stayed up a minute starts that count over.
//! - A recording has started once the engine says so **and** encoded
//!   pictures are going into the file. The engine's word alone is not
//!   enough: an encoder can start and produce nothing.
//! - A start that fails is tried again with a fresh recorder process until
//!   the start window runs out. Each failure says why in the activity.
//! - A recording with no new picture for 10 s is over: the recorder process
//!   is replaced and what was recorded is kept.
//! - Under 1 GB free on the recordings disk nothing is started, and a
//!   recording is stopped cleanly. Under 10 GB the activity warns, at most
//!   every 6 hours. The disk is looked at every 5 s while recording.
//! - The PC is kept awake while a recording runs.
//! - Each start names the ways to record, first to last, planned from the
//!   quality settings, the screen and the encoders the PC has
//!   (`encoders::plan`). An encoder that would not start, or started and
//!   encoded nothing, is left out of the next plans for a while
//!   (`encoders::LeftOut`).
//! - A change of quality is used from the next start. A recording in
//!   progress keeps the quality it began with.
//!
//! The file is written under a working name in the recordings folder; the
//! session names it. OBS writes it in fragments and makes a normal MP4 of
//! it at a clean stop, so a file from a recorder process that died is still
//! playable. `finished_file` says in the activity when a file was left that
//! way.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::encoders::{self, LeftOut, LeftOutFor, PcFacts, Remembered};
use crate::game::GameIdentity;
use crate::platform::{self, DiskSpace};
use crate::quality::{Quality, Screen};
use crate::recorder::{Capabilities, Recorder, RecorderCheck, StartState};
use crate::recorder_process::protocol::{Command, EngineKind, Event, VideoSettings};
use crate::recorder_process::{Notice, RecorderProcess, ShortRecording};
use crate::retention::GIB;
use crate::settings::Settings;
use crate::test_recording::TestRecordingError;
use crate::{mp4, recorder_process};

/// The start window: a start that fails is tried again for this long.
const START_WINDOW: Duration = Duration::from_secs(120);
/// How long the recorder process may take to answer a start. It tries
/// every encoder the PC has before it answers.
const STARTED_WITHIN: Duration = Duration::from_secs(30);
/// How long the recorder process may take to say it is ready.
const READY_WITHIN: Duration = Duration::from_secs(30);
/// How long a stopped recording may take to finish its file.
const STOPPED_WITHIN: Duration = Duration::from_secs(40);
/// A recording with no new encoded picture for this long is not recording.
const NO_PICTURE_FOR: Duration = Duration::from_secs(10);
/// The waits before a recorder process that ended is started again. The
/// last one repeats.
const RESTART_AFTER: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(300),
];
/// A recorder process that was ready this long ended for a new reason, so
/// the waits start over.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
/// How often the recordings disk is looked at while recording.
const DISK_CHECK_INTERVAL: Duration = Duration::from_secs(5);
/// Less free space than this stops a recording, and keeps one from starting.
const STOP_BELOW: u64 = GIB;
/// Less free space than this is warned about.
const WARN_BELOW: u64 = 10 * GIB;
/// The least time between two warnings about free space.
const WARN_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How long the setup checklist's test recording is.
const TEST_LENGTH: Duration = Duration::from_secs(5);

/// The recorder process, as far as the built-in recorder needs it. A fake
/// stands in for it in tests, saying what OBS's engine would.
pub trait ProcessLink {
    /// Starts the process unless it is running.
    fn start(&mut self) -> io::Result<()>;
    fn is_running(&self) -> bool;
    fn send(&mut self, command: &Command) -> io::Result<()>;
    /// What the process did since the last look, waiting up to `timeout`.
    fn next(&mut self, timeout: Duration) -> Option<Notice>;
    /// Ends the process at once. No [`Notice::Exited`] follows.
    fn kill(&mut self);
    /// The whole exchange for one short recording. Blocks for its length.
    fn record_for(
        &mut self,
        file: PathBuf,
        video: VideoSettings,
        length: Duration,
    ) -> Result<ShortRecording, String>;
}

impl ProcessLink for RecorderProcess {
    fn start(&mut self) -> io::Result<()> {
        RecorderProcess::start(self)
    }

    fn is_running(&self) -> bool {
        RecorderProcess::is_running(self)
    }

    fn send(&mut self, command: &Command) -> io::Result<()> {
        RecorderProcess::send(self, command)
    }

    fn next(&mut self, timeout: Duration) -> Option<Notice> {
        RecorderProcess::next(self, timeout)
    }

    fn kill(&mut self) {
        RecorderProcess::kill(self);
    }

    fn record_for(
        &mut self,
        file: PathBuf,
        video: VideoSettings,
        length: Duration,
    ) -> Result<ShortRecording, String> {
        RecorderProcess::record_for(self, file, video, length)
    }
}

/// What the built-in recorder asks of the PC.
pub trait Pc {
    /// The disk holding `folder`; `None` if it cannot be read.
    fn disk_space(&self, folder: &Path) -> Option<DiskSpace>;
    /// Keeps the PC from going to sleep, or lets it again.
    fn keep_awake(&mut self, awake: bool);
    /// The main screen. `None` when it cannot be read.
    fn screen(&self) -> Option<Screen>;
    /// What can make an encoder that failed work again.
    fn facts(&self) -> PcFacts;
    /// The time of day, in seconds since 1970.
    fn wall(&self) -> u64;
}

/// The real PC.
pub struct ThisPc;

impl Pc for ThisPc {
    fn disk_space(&self, folder: &Path) -> Option<DiskSpace> {
        platform::disk_space(folder)
    }

    fn keep_awake(&mut self, awake: bool) {
        platform::keep_awake(awake);
    }

    fn screen(&self) -> Option<Screen> {
        platform::main_screen()
    }

    fn facts(&self) -> PcFacts {
        PcFacts {
            driver: platform::graphics_drivers(),
            started: platform::pc_started(),
        }
    }

    fn wall(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    }
}

/// Whether the built-in recorder could record now, for the setup checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// The recorder process is coming up for the first time.
    Starting,
    /// OBS's engine is up and found a video encoder.
    Ready,
    /// OBS's engine is up and found no video encoder.
    NoEncoder,
    /// The recorder process runs its stand-in engine, which records nothing.
    StandIn,
    /// The recorder process is not up, and why. It is being started again.
    Failed(String),
}

enum Process {
    /// Not running. Started at `start_at`.
    Down { start_at: Duration },
    /// Started at `since`; has not said it is ready.
    ComingUp { since: Duration },
    Ready {
        since: Duration,
        stand_in: bool,
        encoders: Vec<String>,
    },
}

enum Recording {
    Idle,
    /// Asked for by the session; tried until `deadline`.
    Starting {
        deadline: Duration,
        attempt: Attempt,
    },
    /// Encoded pictures are going into `file`.
    Running {
        file: PathBuf,
        frames: u64,
        /// When `frames` last grew.
        last_picture_at: Duration,
        next_disk_check: Duration,
    },
    /// Ended by itself; `file` waits for the session to ask for it.
    Ended {
        file: PathBuf,
        /// The recorder process was told to stop and has not answered.
        stopping: bool,
    },
}

enum Attempt {
    /// Waiting for a recorder process that is ready.
    Waiting,
    /// The start was sent at `at`.
    Asked { at: Duration, file: PathBuf },
    /// The engine started at `since`; no encoded picture was seen yet.
    Unconfirmed { since: Duration, file: PathBuf },
}

/// A recording the session stopped, until it asks for the file.
struct Stopped {
    file: PathBuf,
    /// The recorder process was told to stop and has not answered.
    awaiting: bool,
}

pub struct BuiltInRecorder<L: ProcessLink, P: Pc> {
    link: L,
    pc: P,
    folder: PathBuf,
    /// The game being recorded, for the log.
    game: String,
    /// The quality the next start is planned from. `None` until the first
    /// settings arrive.
    quality: Option<Quality>,
    /// The encoders that failed lately.
    left_out: LeftOut,
    /// Where `left_out` is kept between runs of the app.
    memory: Option<PathBuf>,
    /// The encoder the engine last started with.
    encoder: Option<String>,
    process: Process,
    /// How many times in a row the recorder process ended early.
    early_ends: usize,
    /// Why the recorder process is not up, until one is ready again.
    trouble: Option<String>,
    /// Why the engine of the process now ending did not start.
    engine_trouble: Option<String>,
    recording: Recording,
    stopped: Option<Stopped>,
    /// When progress was last asked for, so each moment asks once.
    asked_progress_at: Option<Duration>,
    /// When free space was last warned about.
    warned_space_at: Option<Duration>,
    /// The time of the last tick or poll.
    now: Duration,
    last_test: Option<ShortRecording>,
}

impl BuiltInRecorder<RecorderProcess, ThisPc> {
    /// The recorder that records with the recorder process shipped beside
    /// the running exe.
    pub fn beside_current_exe() -> Self {
        let process = RecorderProcess::beside_current_exe().unwrap_or_else(|e| {
            log::warn!("the app cannot tell where it is installed: {e}");
            RecorderProcess::new(recorder_process::PROGRAM)
        });
        Self::new(process, ThisPc)
    }
}

/// What the file at `path` remembers about encoders. Nothing when it is
/// missing or cannot be read.
fn load_memory(path: &Path) -> Remembered {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            serde_json::from_str(&text)
                .inspect_err(|e| log::warn!("the encoder memory is unreadable, starting over: {e}"))
                .ok()
        })
        .unwrap_or_default()
}

impl<L: ProcessLink, P: Pc> BuiltInRecorder<L, P> {
    pub fn new(link: L, pc: P) -> Self {
        let left_out = LeftOut::new(Remembered::default(), &pc.facts(), pc.wall());
        Self {
            link,
            pc,
            folder: PathBuf::new(),
            game: "the game".to_string(),
            quality: None,
            left_out,
            memory: None,
            encoder: None,
            process: Process::Down {
                start_at: Duration::ZERO,
            },
            early_ends: 0,
            trouble: None,
            engine_trouble: None,
            recording: Recording::Idle,
            stopped: None,
            asked_progress_at: None,
            warned_space_at: None,
            now: Duration::ZERO,
            last_test: None,
        }
    }

    /// Keeps what is learnt about encoders that fail in `file`, and starts
    /// from what an earlier run of the app left there.
    pub fn with_memory(mut self, file: PathBuf) -> Self {
        self.left_out = LeftOut::new(load_memory(&file), &self.pc.facts(), self.pc.wall());
        self.memory = Some(file);
        self.save_memory();
        self
    }

    fn save_memory(&self) {
        let Some(file) = &self.memory else {
            return;
        };
        let saved = serde_json::to_string_pretty(self.left_out.remembered())
            .map_err(io::Error::from)
            .and_then(|text| {
                if let Some(folder) = file.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(file, text)
            });
        if let Err(e) = saved {
            log::warn!("could not keep the encoder memory: {e}");
        }
    }

    /// The ways to make the next recording, first to last.
    fn video(&self) -> VideoSettings {
        let Process::Ready { encoders, .. } = &self.process else {
            return VideoSettings::default();
        };
        let screen = self.pc.screen().unwrap_or_else(|| {
            log::warn!("Windows does not say what the screen is; taking it for 1920×1080 at 60");
            Screen::ASSUMED
        });
        let (now, wall) = (self.now, self.pc.wall());
        let attempts = encoders::plan(
            &self.quality.unwrap_or_default(),
            screen,
            encoders,
            |encoder| self.left_out.is_left_out(encoder, now, wall),
        );
        VideoSettings { attempts }
    }

    /// Notes that `encoder` did not record, and leaves it out for a while.
    fn encoder_failed(&mut self, encoder: &str, reason: &str) {
        let wall = self.pc.wall();
        match self.left_out.failed(encoder, self.now, wall) {
            LeftOutFor::Run(wait) => log::warn!(
                "the encoder {encoder} did not record ({reason}); it is left out for {} minutes",
                wait.as_secs() / 60
            ),
            LeftOutFor::Week => log::warn!(
                "the encoder {encoder} did not record ({reason}), as in an earlier run of the \
                 app; it is left out for a week, or until the graphics driver is updated, the \
                 PC is restarted or a quality is chosen again"
            ),
        }
        self.save_memory();
    }

    /// Whether a recording could start now.
    pub fn readiness(&self) -> Readiness {
        match &self.process {
            Process::Ready { stand_in: true, .. } => Readiness::StandIn,
            Process::Ready { encoders, .. } if encoders::in_order(encoders).is_empty() => {
                Readiness::NoEncoder
            }
            Process::Ready { .. } => Readiness::Ready,
            _ => match &self.trouble {
                Some(trouble) => Readiness::Failed(trouble.clone()),
                None => Readiness::Starting,
            },
        }
    }

    /// The last test recording that passed, with what its file turned out
    /// to be.
    pub fn last_test_recording(&self) -> Option<&ShortRecording> {
        self.last_test.as_ref()
    }

    /// Why nothing can be recorded however long it is waited for. `None`
    /// while a recording can start, or could once the process is up.
    fn cannot_record(&self) -> Option<&'static str> {
        match self.readiness() {
            Readiness::StandIn => Some("the stand-in recorder records nothing"),
            Readiness::NoEncoder => Some("the recorder found no video encoder"),
            _ => None,
        }
    }

    /// Does everything that is due at `now`: hears the recorder process,
    /// keeps it running, and moves the recording on.
    fn advance(&mut self, now: Duration) {
        self.now = now;
        while let Some(notice) = self.link.next(Duration::ZERO) {
            self.hear(notice);
        }
        self.keep_process_running();
        self.advance_start();
        self.watch_recording();
    }

    fn keep_process_running(&mut self) {
        let now = self.now;
        match self.process {
            Process::Down { start_at } if now >= start_at => match self.link.start() {
                Ok(()) => self.process = Process::ComingUp { since: now },
                Err(e) => self.process_ended(format!("could not be started: {e}")),
            },
            Process::ComingUp { since } if now.saturating_sub(since) >= READY_WITHIN => {
                self.link.kill();
                self.process_ended(format!(
                    "took more than {} s to be ready",
                    READY_WITHIN.as_secs()
                ));
            }
            // A test recording that went wrong ends the process itself.
            Process::Ready { .. } if !self.link.is_running() => {
                self.process_ended("stopped by itself".into());
            }
            _ => {}
        }
    }

    /// Notes that the recorder process is gone and when it is started again.
    fn process_ended(&mut self, why: String) {
        if matches!(self.process, Process::Ready { since, .. }
            if self.now.saturating_sub(since) >= HEALTHY_AFTER)
        {
            self.early_ends = 0;
        }
        let wait = RESTART_AFTER[self.early_ends.min(RESTART_AFTER.len() - 1)];
        self.early_ends += 1;
        self.process = Process::Down {
            start_at: self.now + wait,
        };
        log::warn!(
            "the recorder process {why}; starting it again in {} s",
            wait.as_secs()
        );
        self.trouble = Some(format!("The recorder process {why}."));
    }

    fn hear(&mut self, notice: Notice) {
        let now = self.now;
        match notice {
            Notice::Event(Event::Ready {
                engine,
                version,
                encoders,
            }) => {
                log::info!("the recorder is ready ({engine:?} {version}, encoders: {encoders:?})");
                self.trouble = None;
                self.process = Process::Ready {
                    since: now,
                    stand_in: engine == EngineKind::StandIn,
                    encoders,
                };
            }
            Notice::Event(Event::EngineFailed { reason }) => {
                // The exit that follows is what restarts it.
                log::warn!("the recorder's engine did not start: {reason}");
                self.engine_trouble = Some(format!(
                    "The recorder's engine did not start: {}.",
                    reason.trim_end_matches('.')
                ));
            }
            Notice::Exited(code) => {
                let engine_trouble = self.engine_trouble.take();
                self.process_ended(match (&engine_trouble, code) {
                    (Some(_), _) => "could not start its engine".to_string(),
                    (None, Some(code)) => format!("stopped by itself (exit code {code})"),
                    (None, None) => "stopped by itself".to_string(),
                });
                // The engine's own reason says more than the exit does.
                if engine_trouble.is_some() {
                    self.trouble = engine_trouble;
                }
                self.recording_lost_its_process();
            }
            Notice::Event(Event::Started {
                file,
                encoder,
                hardware,
            }) => {
                if let Recording::Starting { attempt, .. } = &mut self.recording
                    && matches!(attempt, Attempt::Asked { file: asked, .. } if *asked == file)
                {
                    let by = if hardware {
                        "the graphics card"
                    } else {
                        "the processor"
                    };
                    log::info!("the engine started recording, encoding with {encoder} on {by}");
                    *attempt = Attempt::Unconfirmed { since: now, file };
                    self.encoder = Some(encoder);
                }
            }
            Notice::Event(Event::StartFailed { reason }) => {
                if matches!(
                    self.recording,
                    Recording::Starting {
                        attempt: Attempt::Asked { .. },
                        ..
                    }
                ) {
                    self.attempt_failed(&reason);
                }
            }
            Notice::Event(Event::Progress { frames }) => self.hear_progress(frames),
            Notice::Event(Event::EncoderFailed { encoder, reason }) => {
                self.encoder_failed(&encoder, &reason);
            }
            Notice::Event(Event::Stopped { .. } | Event::StopFailed { .. }) => {
                if let Recording::Ended { stopping, .. } = &mut self.recording {
                    *stopping = false;
                }
            }
        }
    }

    fn hear_progress(&mut self, frames: Option<u64>) {
        let now = self.now;
        match &mut self.recording {
            Recording::Starting { attempt, .. } => {
                let Attempt::Unconfirmed { file, .. } = attempt else {
                    return;
                };
                // An engine that cannot count is taken at its word.
                if frames == Some(0) {
                    return;
                }
                log::info!("recording {} into {:?}", self.game, file.file_name());
                self.recording = Recording::Running {
                    file: std::mem::take(file),
                    frames: frames.unwrap_or(0),
                    last_picture_at: now,
                    next_disk_check: now + DISK_CHECK_INTERVAL,
                };
                self.pc.keep_awake(true);
                // An encoder that records is no longer one that fails.
                if let Some(encoder) = &self.encoder
                    && self.left_out.worked(encoder)
                {
                    self.save_memory();
                }
            }
            Recording::Running {
                frames: seen,
                last_picture_at,
                ..
            } if frames.is_none_or(|frames| frames > *seen) => {
                *seen = frames.unwrap_or(*seen);
                *last_picture_at = now;
            }
            _ => {}
        }
    }

    /// Sends the start once the recorder process is ready, and gives the
    /// start up when its window or one of its waits runs out.
    fn advance_start(&mut self) {
        let now = self.now;
        let Recording::Starting { deadline, attempt } = &self.recording else {
            return;
        };
        // What the attempt waits for, and since when.
        let (waiting, asked_at, started_at) = match attempt {
            Attempt::Waiting => (true, None, None),
            Attempt::Asked { at, .. } => (false, Some(*at), None),
            Attempt::Unconfirmed { since, .. } => (false, None, Some(*since)),
        };
        if now >= *deadline {
            log::warn!(
                "the recording did not start within {} s; it is not recorded",
                START_WINDOW.as_secs()
            );
            if !waiting {
                self.abandon_attempt("gave no recording in time");
            }
            self.recording = Recording::Idle;
            return;
        }
        if let Some(why) = self.cannot_record() {
            log::warn!("not recording: {why}");
            self.recording = Recording::Idle;
            return;
        }
        let since = |at: Duration| now.saturating_sub(at);
        match (asked_at, started_at) {
            _ if waiting => {
                if !matches!(self.process, Process::Ready { .. }) {
                    return;
                }
                let file = working_name(&self.folder);
                let start = Command::Start {
                    file: file.clone(),
                    video: self.video(),
                };
                // A start that cannot be sent means the process is going;
                // its exit is heard next and a new one gets the start.
                if self.link.send(&start).is_ok()
                    && let Recording::Starting { attempt, .. } = &mut self.recording
                {
                    *attempt = Attempt::Asked { at: now, file };
                }
            }
            (Some(at), _) if since(at) >= STARTED_WITHIN => {
                self.attempt_failed(&format!(
                    "the recorder process did not answer within {} s",
                    STARTED_WITHIN.as_secs()
                ));
            }
            (_, Some(at)) if since(at) >= NO_PICTURE_FOR => {
                if let Some(encoder) = self.encoder.take() {
                    self.encoder_failed(&encoder, "it started and encoded no picture");
                }
                self.attempt_failed(&format!(
                    "the engine started but encoded no picture for {} s",
                    NO_PICTURE_FOR.as_secs()
                ));
            }
            (_, Some(_)) => self.ask_progress(),
            _ => {}
        }
    }

    /// A start did not work: says why, and tries again with a fresh
    /// recorder process while the start window lasts.
    fn attempt_failed(&mut self, reason: &str) {
        log::warn!("the recording did not start: {reason}; trying again");
        self.abandon_attempt("is replaced after a start that failed");
    }

    /// Ends the recorder process, which may hold a recording nothing was
    /// seen of, and removes that recording's file.
    fn abandon_attempt(&mut self, why: &str) {
        self.link.kill();
        self.process_ended(why.to_string());
        self.recording_lost_its_process();
    }

    /// The recorder process is gone: whatever it was recording is over.
    fn recording_lost_its_process(&mut self) {
        match &mut self.recording {
            Recording::Starting { attempt, .. } => {
                if let Attempt::Asked { file, .. } | Attempt::Unconfirmed { file, .. } = attempt {
                    // Nothing was seen to go into it.
                    let _ = std::fs::remove_file(file);
                }
                *attempt = Attempt::Waiting;
            }
            Recording::Running { file, .. } => {
                log::warn!(
                    "the recording ended with the recorder process; what was recorded is kept"
                );
                self.recording = Recording::Ended {
                    file: std::mem::take(file),
                    stopping: false,
                };
                self.pc.keep_awake(false);
            }
            Recording::Ended { stopping, .. } => *stopping = false,
            Recording::Idle => {}
        }
    }

    /// Watches a running recording: that pictures keep coming, and that the
    /// disk is not filling up.
    fn watch_recording(&mut self) {
        let now = self.now;
        let Recording::Running {
            last_picture_at,
            next_disk_check,
            ..
        } = &mut self.recording
        else {
            return;
        };
        if now.saturating_sub(*last_picture_at) >= NO_PICTURE_FOR {
            log::warn!(
                "the recording got no new picture for {} s",
                NO_PICTURE_FOR.as_secs()
            );
            self.link.kill();
            self.process_ended("is replaced after a recording that stalled".into());
            self.recording_lost_its_process();
            return;
        }
        if now >= *next_disk_check {
            *next_disk_check = now + DISK_CHECK_INTERVAL;
            if !self.has_room() {
                log::warn!("stopping the recording to leave the disk some room");
                self.end_recording_cleanly();
                return;
            }
        }
        self.ask_progress();
    }

    /// Stops a running recording without being asked to. The session finds
    /// it ended and asks for the file.
    fn end_recording_cleanly(&mut self) {
        let Recording::Running { file, .. } = &mut self.recording else {
            return;
        };
        let file = std::mem::take(file);
        let stopping = self.link.send(&Command::Stop).is_ok();
        self.recording = Recording::Ended { file, stopping };
        self.pc.keep_awake(false);
    }

    /// Whether the recordings disk has room to record, warning when it is
    /// getting short. A disk that cannot be read is taken to have room.
    fn has_room(&mut self) -> bool {
        let Some(space) = self.pc.disk_space(&self.folder) else {
            return true;
        };
        if space.free < STOP_BELOW {
            log::warn!(
                "under 1 GB is free on the recordings disk ({} MB)",
                space.free / (1024 * 1024)
            );
            return false;
        }
        let warned_lately = self
            .warned_space_at
            .is_some_and(|at| self.now.saturating_sub(at) < WARN_EVERY);
        if space.free < WARN_BELOW && !warned_lately {
            self.warned_space_at = Some(self.now);
            log::warn!(
                "only {} GB is free on the recordings disk; a recording stops when under 1 GB is",
                space.free / GIB
            );
        }
        true
    }

    fn ask_progress(&mut self) {
        if self.asked_progress_at == Some(self.now) {
            return;
        }
        self.asked_progress_at = Some(self.now);
        // A process that is gone says so itself.
        let _ = self.link.send(&Command::Progress);
    }

    /// Waits for the recorder process to finish the file it was told to
    /// stop.
    fn await_stopped(&mut self) {
        let deadline = Instant::now() + STOPPED_WITHIN;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.link.next(left) {
                Some(Notice::Event(Event::Stopped { .. })) => return,
                Some(Notice::Event(Event::StopFailed { reason })) => {
                    log::warn!("the recording did not stop cleanly: {reason}");
                    return;
                }
                Some(Notice::Exited(code)) => {
                    self.process_ended(match code {
                        Some(code) => format!("stopped by itself (exit code {code})"),
                        None => "stopped by itself".into(),
                    });
                    return;
                }
                // The answers to what was asked before the stop.
                Some(Notice::Event(_)) => {}
                None if self.link.is_running() => {
                    self.link.kill();
                    self.process_ended(format!(
                        "did not finish the file within {} s",
                        STOPPED_WITHIN.as_secs()
                    ));
                    return;
                }
                None => return,
            }
        }
    }
}

/// A name no file in `folder` has, for a recording until it is named.
fn working_name(folder: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    (0..)
        .map(|n| match n {
            0 => folder.join(format!("recording-{stamp}.mp4")),
            n => folder.join(format!("recording-{stamp}-{n}.mp4")),
        })
        .find(|file| !file.exists())
        .expect("some name is free")
}

impl<L: ProcessLink, P: Pc> Recorder for BuiltInRecorder<L, P> {
    /// Pause, instant replay and screenshots come with later work.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn setup_checks(&self) -> &'static [RecorderCheck] {
        &[RecorderCheck::BuiltIn]
    }

    fn follow(&mut self, game: &GameIdentity) {
        self.game = game.name.to_string();
    }

    fn apply_settings(&mut self, settings: &Settings) {
        let quality = settings.quality;
        match self.quality {
            Some(now) if now == quality => return,
            // Choosing again is also a wish to try every encoder again.
            Some(_) => {
                self.left_out.fresh_choice();
                self.save_memory();
                if matches!(self.recording, Recording::Idle) {
                    log::info!("the quality changed: {quality:?}");
                } else {
                    log::info!(
                        "the quality changed: {quality:?}; it is used from the next recording"
                    );
                }
            }
            None => log::info!("the quality: {quality:?}"),
        }
        self.quality = Some(quality);
    }

    fn set_recordings_folder(&mut self, folder: &Path) {
        self.folder = folder.to_path_buf();
    }

    fn start(&mut self, _since: SystemTime, now: Duration) {
        self.now = now;
        self.stopped = None;
        if !self.has_room() {
            log::warn!("not recording: the recordings disk has no room");
            self.recording = Recording::Idle;
            return;
        }
        self.recording = Recording::Starting {
            deadline: now + START_WINDOW,
            attempt: Attempt::Waiting,
        };
        self.advance(now);
    }

    fn start_state(&mut self, now: Duration) -> StartState {
        self.advance(now);
        match self.recording {
            Recording::Starting { .. } => StartState::Starting,
            Recording::Running { .. } => StartState::Started,
            Recording::Idle | Recording::Ended { .. } => StartState::Failed,
        }
    }

    fn tick(&mut self, now: Duration) {
        self.advance(now);
    }

    fn stop(&mut self) -> bool {
        let (file, awaiting) = match std::mem::replace(&mut self.recording, Recording::Idle) {
            Recording::Idle
            | Recording::Starting {
                attempt: Attempt::Waiting,
                ..
            } => return false,
            // The start is answered first and the stop after it, so a
            // recording that starts late is still stopped.
            Recording::Starting {
                attempt: Attempt::Asked { file, .. } | Attempt::Unconfirmed { file, .. },
                ..
            } => (file, self.link.send(&Command::Stop).is_ok()),
            Recording::Running { file, .. } => {
                self.pc.keep_awake(false);
                (file, self.link.send(&Command::Stop).is_ok())
            }
            Recording::Ended { file, stopping } => (file, stopping),
        };
        self.stopped = Some(Stopped { file, awaiting });
        true
    }

    fn finished_file(&mut self) -> Option<PathBuf> {
        let Stopped { file, awaiting } = self.stopped.take()?;
        if awaiting {
            self.await_stopped();
        }
        if !file.exists() {
            log::warn!("no file came of the recording");
            return None;
        }
        match mp4::facts(&file) {
            Ok(facts) if facts.fragmented => log::warn!(
                "the recording was not finished cleanly: it is saved in fragments, which some \
                 players and editors do not open"
            ),
            Ok(_) => {}
            Err(e) => log::warn!("the recording was saved but cannot be read back: {e}"),
        }
        Some(file)
    }

    fn test_recording(&mut self) -> Result<PathBuf, TestRecordingError> {
        let failed = |detail: String| TestRecordingError::RecorderFailed { detail };
        match self.readiness() {
            Readiness::Ready => {}
            Readiness::Starting => {
                return Err(failed(
                    "The recorder is still starting. Try again in a moment.".into(),
                ));
            }
            Readiness::NoEncoder => {
                return Err(failed("The recorder found no video encoder.".into()));
            }
            Readiness::StandIn => {
                return Err(failed(
                    "The stand-in recorder records nothing. Real recording needs Windows.".into(),
                ));
            }
            Readiness::Failed(why) => return Err(failed(why)),
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let file = std::env::temp_dir().join(format!("test-recording-{stamp}.mp4"));
        log::info!("test recording: starting");
        let recording = self
            .link
            .record_for(file, self.video(), TEST_LENGTH)
            .inspect_err(|reason| log::warn!("test recording: failed: {reason}"))
            .map_err(failed)?;
        log::info!("test recording: passed, recorded {:?}", recording.file);
        let file = recording.file.clone();
        self.last_test = Some(recording);
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::fs;
    use std::rc::Rc;

    use super::*;
    use crate::game::DEADLOCK;
    use crate::mp4::testing::{boxed, moov, normal};

    /// What the fake recorder process does when told to start a recording.
    #[derive(Clone, PartialEq)]
    enum OnStart {
        /// Says it started and writes the file as OBS does, in fragments.
        Starts,
        Fails(&'static str),
        Silent,
    }

    /// A recorder process that says what OBS's engine would.
    struct Wire {
        running: bool,
        /// How many processes were started.
        started: u32,
        kills: u32,
        /// Every command sent to a running process.
        sent: Vec<Command>,
        notices: VecDeque<Notice>,
        cannot_spawn: bool,
        /// What a new process says first. `None` for one that says nothing.
        ready: Option<Event>,
        on_start: OnStart,
        /// What it answers when asked for progress. `None` is no answer.
        frames: Option<Option<u64>>,
        /// The file of the recording it holds.
        recording: Option<PathBuf>,
        answers_stop: bool,
        short: Result<ShortRecording, String>,
        /// The encoders that will not start.
        broken: Vec<&'static str>,
        /// What the last short recording was asked for.
        short_video: Option<VideoSettings>,
    }

    #[derive(Clone)]
    struct FakeLink(Rc<RefCell<Wire>>);

    fn obs(encoders: &[&str]) -> Event {
        Event::Ready {
            engine: EngineKind::Obs,
            version: "32.1.0".into(),
            encoders: encoders.iter().map(|id| id.to_string()).collect(),
        }
    }

    fn fragments() -> Vec<u8> {
        [
            boxed(b"ftyp", b"isom\0\0\0\0"),
            moov(1000, 0),
            boxed(b"moof", &[0; 16]),
            boxed(b"mdat", &[7; 64]),
        ]
        .concat()
    }

    impl ProcessLink for FakeLink {
        fn start(&mut self) -> io::Result<()> {
            let mut wire = self.0.borrow_mut();
            if wire.cannot_spawn {
                return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
            }
            if !wire.running {
                wire.running = true;
                wire.started += 1;
                wire.recording = None;
                if let Some(ready) = wire.ready.clone() {
                    wire.notices.push_back(Notice::Event(ready));
                }
            }
            Ok(())
        }

        fn is_running(&self) -> bool {
            self.0.borrow().running
        }

        fn send(&mut self, command: &Command) -> io::Result<()> {
            let mut wire = self.0.borrow_mut();
            if !wire.running {
                return Err(io::Error::new(io::ErrorKind::NotConnected, "not running"));
            }
            wire.sent.push(command.clone());
            let answer = match command {
                Command::Start { file, video } => match wire.on_start.clone() {
                    OnStart::Starts => {
                        // As the engine does: the first way that starts,
                        // after saying which encoders would not.
                        let broken = wire.broken.clone();
                        let works = |id: &String| !broken.contains(&id.as_str());
                        let mut failed: Vec<&String> = Vec::new();
                        let mut started = None;
                        for attempt in &video.attempts {
                            if works(&attempt.encoder) {
                                started = Some(attempt.encoder.clone());
                                break;
                            }
                            if !failed.contains(&&attempt.encoder) {
                                failed.push(&attempt.encoder);
                            }
                        }
                        for encoder in failed {
                            wire.notices
                                .push_back(Notice::Event(Event::EncoderFailed {
                                    encoder: encoder.clone(),
                                    reason: "no session".into(),
                                }));
                        }
                        match started {
                            Some(encoder) => {
                                fs::write(file, fragments()).unwrap();
                                wire.recording = Some(file.clone());
                                Some(Event::Started {
                                    file: file.clone(),
                                    hardware: encoders::is_hardware(&encoder),
                                    encoder,
                                })
                            }
                            None => Some(Event::StartFailed {
                                reason: "no encoder started".into(),
                            }),
                        }
                    }
                    OnStart::Fails(reason) => Some(Event::StartFailed {
                        reason: reason.into(),
                    }),
                    OnStart::Silent => None,
                },
                Command::Progress => wire.frames.map(|frames| Event::Progress { frames }),
                Command::Stop if !wire.answers_stop => None,
                Command::Stop => Some(match wire.recording.take() {
                    Some(file) => {
                        fs::write(&file, normal(60, 4096)).unwrap();
                        Event::Stopped { file }
                    }
                    None => Event::StopFailed {
                        reason: "nothing is recording".into(),
                    },
                }),
                Command::Shutdown => None,
            };
            wire.notices.extend(answer.map(Notice::Event));
            Ok(())
        }

        fn next(&mut self, _timeout: Duration) -> Option<Notice> {
            let mut wire = self.0.borrow_mut();
            let notice = wire.notices.pop_front()?;
            if matches!(notice, Notice::Exited(_)) {
                wire.running = false;
            }
            Some(notice)
        }

        fn kill(&mut self) {
            let mut wire = self.0.borrow_mut();
            wire.running = false;
            wire.kills += 1;
            wire.notices.clear();
        }

        fn record_for(
            &mut self,
            _file: PathBuf,
            video: VideoSettings,
            _length: Duration,
        ) -> Result<ShortRecording, String> {
            self.0.borrow_mut().short_video = Some(video);
            self.0.borrow().short.clone()
        }
    }

    #[derive(Default)]
    struct Disk {
        free: Option<u64>,
        /// Each change of whether the PC is kept awake.
        awake: Vec<bool>,
        screen: Option<Screen>,
        /// The graphics driver's version.
        driver: &'static str,
    }

    #[derive(Clone)]
    struct FakePc(Rc<RefCell<Disk>>);

    impl Pc for FakePc {
        fn disk_space(&self, _folder: &Path) -> Option<DiskSpace> {
            let free = self.0.borrow().free?;
            Some(DiskSpace {
                free,
                total: 500 * GIB,
            })
        }

        fn keep_awake(&mut self, awake: bool) {
            self.0.borrow_mut().awake.push(awake);
        }

        fn screen(&self) -> Option<Screen> {
            self.0.borrow().screen
        }

        fn facts(&self) -> PcFacts {
            PcFacts {
                driver: self.0.borrow().driver.to_string(),
                started: 1_000_000,
            }
        }

        fn wall(&self) -> u64 {
            1_000_600
        }
    }

    struct Fixture {
        recorder: BuiltInRecorder<FakeLink, FakePc>,
        wire: Rc<RefCell<Wire>>,
        disk: Rc<RefCell<Disk>>,
        folder: tempfile::TempDir,
        now: Duration,
    }

    impl Fixture {
        /// A recorder whose process comes up with one graphics card
        /// encoder, counts frames, and has a disk with plenty of room.
        fn new() -> Self {
            Self::on_pc(None, "32.0.15.6094")
        }

        /// The same, on a PC with this graphics driver, keeping what it
        /// learns about encoders in `memory`.
        fn on_pc(memory: Option<&Path>, driver: &'static str) -> Self {
            let wire = Rc::new(RefCell::new(Wire {
                running: false,
                started: 0,
                kills: 0,
                sent: Vec::new(),
                notices: VecDeque::new(),
                cannot_spawn: false,
                ready: Some(obs(&["obs_nvenc_h264_tex", "obs_x264"])),
                on_start: OnStart::Starts,
                frames: Some(Some(0)),
                recording: None,
                answers_stop: true,
                short: Err("not set up".into()),
                broken: Vec::new(),
                short_video: None,
            }));
            let disk = Rc::new(RefCell::new(Disk {
                free: Some(200 * GIB),
                awake: Vec::new(),
                screen: Some(Screen {
                    width: 1920,
                    height: 1080,
                    refresh: 144,
                }),
                driver,
            }));
            let folder = tempfile::tempdir().unwrap();
            let mut recorder = BuiltInRecorder::new(FakeLink(wire.clone()), FakePc(disk.clone()));
            if let Some(memory) = memory {
                recorder = recorder.with_memory(memory.to_path_buf());
            }
            recorder.set_recordings_folder(folder.path());
            recorder.follow(&DEADLOCK);
            Self {
                recorder,
                wire,
                disk,
                folder,
                now: Duration::ZERO,
            }
        }

        /// Lets `seconds` pass, a tick a second, and returns the state
        /// after the last.
        fn run(&mut self, seconds: u64) -> StartState {
            let mut state = StartState::Failed;
            for _ in 0..seconds {
                self.now += Duration::from_secs(1);
                self.recorder.tick(self.now);
                state = self.recorder.start_state(self.now);
            }
            state
        }

        fn start(&mut self) {
            self.recorder.start(SystemTime::now(), self.now);
        }

        /// Starts a recording and runs it until pictures are seen.
        fn record(&mut self) {
            self.run(1);
            self.start();
            self.wire.borrow_mut().frames = Some(Some(30));
            assert_eq!(self.run(2), StartState::Started);
        }

        /// The files the recorder process was told to record into.
        fn files(&self) -> Vec<PathBuf> {
            let wire = self.wire.borrow();
            wire.sent
                .iter()
                .filter_map(|command| match command {
                    Command::Start { file, .. } => Some(file.clone()),
                    _ => None,
                })
                .collect()
        }

        /// The ways each start named, as (encoder, B-frames) pairs.
        fn plans(&self) -> Vec<Vec<(String, u8)>> {
            let wire = self.wire.borrow();
            wire.sent
                .iter()
                .filter_map(|command| match command {
                    Command::Start { video, .. } => Some(
                        video
                            .attempts
                            .iter()
                            .map(|attempt| (attempt.encoder.clone(), attempt.b_frames))
                            .collect(),
                    ),
                    _ => None,
                })
                .collect()
        }

        /// Stops the recording and takes its file.
        fn finish(&mut self) {
            assert!(self.recorder.stop());
            assert!(self.recorder.finished_file().is_some());
        }

        fn choose(&mut self, quality: Quality) {
            self.recorder.apply_settings(&Settings {
                quality,
                ..Settings::default()
            });
        }

        fn sent(&self, command: &Command) -> usize {
            let wire = self.wire.borrow();
            wire.sent.iter().filter(|sent| *sent == command).count()
        }

        /// The recorder process ends by itself.
        fn process_dies(&self) {
            let mut wire = self.wire.borrow_mut();
            wire.notices.push_back(Notice::Exited(Some(1)));
        }

        /// Pictures keep coming for `seconds`.
        fn run_recording(&mut self, seconds: u64) -> StartState {
            let mut state = StartState::Failed;
            for _ in 0..seconds {
                {
                    let mut wire = self.wire.borrow_mut();
                    let frames = wire.frames.flatten().unwrap_or(0);
                    wire.frames = Some(Some(frames + 60));
                }
                state = self.run(1);
            }
            state
        }
    }

    #[test]
    fn the_recorder_process_is_started_before_any_match() {
        let mut f = Fixture::new();
        assert_eq!(f.recorder.readiness(), Readiness::Starting);

        f.run(1);

        assert_eq!(f.wire.borrow().started, 1);
        assert_eq!(f.recorder.readiness(), Readiness::Ready);
        assert_eq!(f.recorder.setup_checks(), [RecorderCheck::BuiltIn]);
    }

    #[test]
    fn a_recording_has_started_once_pictures_go_into_the_file() {
        let mut f = Fixture::new();
        f.run(1);

        f.start();
        assert_eq!(
            f.run(3),
            StartState::Starting,
            "the engine says started, but no picture was encoded yet"
        );
        f.wire.borrow_mut().frames = Some(Some(12));

        assert_eq!(f.run(1), StartState::Started);
        let files = f.files();
        assert_eq!(files.len(), 1, "asked for once");
        assert_eq!(files[0].parent(), Some(f.folder.path()));
        assert_eq!(files[0].extension().unwrap(), "mp4");
    }

    #[test]
    fn an_engine_that_cannot_count_pictures_is_taken_at_its_word() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().frames = Some(None);
        f.run(1);

        f.start();

        assert_eq!(f.run(1), StartState::Started);
    }

    #[test]
    fn a_stopped_recording_is_a_normal_mp4_under_its_working_name() {
        let mut f = Fixture::new();
        f.record();

        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();

        assert_eq!(file, f.files()[0]);
        assert!(!mp4::facts(&file).unwrap().fragmented);
        assert_eq!(f.sent(&Command::Stop), 1);
        assert_eq!(f.recorder.start_state(f.now), StartState::Failed);
        assert!(!f.recorder.stop(), "nothing is left to stop");
    }

    #[test]
    fn a_start_asked_for_before_the_process_is_ready_waits_for_it() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = None;
        f.start();
        assert_eq!(f.run(5), StartState::Starting);
        assert!(f.files().is_empty());

        f.wire
            .borrow_mut()
            .notices
            .push_back(Notice::Event(obs(&["obs_x264"])));
        f.wire.borrow_mut().frames = Some(Some(5));

        assert_eq!(f.run(2), StartState::Started);
    }

    #[test]
    fn a_start_that_fails_is_tried_again_with_a_fresh_recorder_process() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().on_start = OnStart::Fails("no encoder started");
        f.run(1);

        f.start();
        assert_eq!(f.run(1), StartState::Starting);
        assert_eq!(f.wire.borrow().kills, 1);
        f.wire.borrow_mut().on_start = OnStart::Starts;
        f.wire.borrow_mut().frames = Some(Some(9));

        // The new process comes up 3 s later and gets the start.
        assert_eq!(f.run(5), StartState::Started);
        assert_eq!(f.wire.borrow().started, 2);
        assert_eq!(f.files().len(), 2);
    }

    #[test]
    fn a_start_that_keeps_failing_is_given_up_when_the_start_window_runs_out() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().on_start = OnStart::Fails("no encoder started");
        f.run(1);

        f.start();
        assert_eq!(f.run(119), StartState::Starting);
        assert_eq!(f.run(2), StartState::Failed);

        // 3 s, 15 s and 60 s after each failure; the next would be late.
        assert_eq!(f.files().len(), 4);
        let asked = f.files().len();
        f.run(600);
        assert_eq!(f.files().len(), asked, "and it is not tried after that");
        assert!(!f.recorder.stop());
    }

    #[test]
    fn an_engine_that_starts_and_encodes_nothing_is_a_failed_start() {
        let mut f = Fixture::new();
        f.run(1);

        f.start();
        assert_eq!(f.run(10), StartState::Starting);
        let first = f.files()[0].clone();
        assert!(first.exists());
        f.run(1);

        assert_eq!(f.wire.borrow().kills, 1, "the process is replaced");
        assert!(!first.exists(), "the empty file is removed");
        f.wire.borrow_mut().frames = Some(Some(3));
        assert_eq!(f.run(5), StartState::Started);
    }

    #[test]
    fn a_recorder_process_that_does_not_answer_a_start_is_replaced() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().on_start = OnStart::Silent;
        f.run(1);

        f.start();
        f.run(29);
        assert_eq!(f.wire.borrow().kills, 0);
        f.run(1);

        assert_eq!(f.wire.borrow().kills, 1);
        assert_eq!(f.recorder.start_state(f.now), StartState::Starting);
    }

    #[test]
    fn a_match_that_ends_while_the_start_is_unanswered_still_stops_it() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();

        // The engine started; no picture was seen yet.
        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();

        assert!(!mp4::facts(&file).unwrap().fragmented);
        assert_eq!(f.sent(&Command::Stop), 1);
    }

    #[test]
    fn stopping_a_start_that_never_reached_the_process_stops_nothing() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = None;
        f.start();
        f.run(2);

        assert!(!f.recorder.stop());
        assert_eq!(f.recorder.finished_file(), None);
        assert_eq!(f.sent(&Command::Stop), 0);
    }

    #[test]
    fn a_recorder_process_that_dies_is_started_again_with_longer_waits() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = None;
        let started_at = |f: &mut Fixture, wanted: u32| {
            let mut seconds = 0;
            while f.wire.borrow().started < wanted {
                f.run(1);
                seconds += 1;
                assert!(seconds < 1000, "never started");
            }
            f.process_dies();
            seconds
        };

        assert_eq!(started_at(&mut f, 1), 1);
        // Each wait is counted from the tick that hears the exit.
        assert_eq!(started_at(&mut f, 2), 1 + 3);
        assert_eq!(started_at(&mut f, 3), 1 + 15);
        assert_eq!(started_at(&mut f, 4), 1 + 60);
        assert_eq!(started_at(&mut f, 5), 1 + 300);
        assert_eq!(started_at(&mut f, 6), 1 + 300, "the last wait repeats");
    }

    #[test]
    fn a_recorder_process_that_stayed_up_a_minute_starts_the_waits_over() {
        let mut f = Fixture::new();
        f.run(1);
        f.process_dies();
        f.run(4);
        f.process_dies();
        f.run(16);
        assert_eq!(f.wire.borrow().started, 3);

        f.run(60);
        f.process_dies();
        f.run(4);

        assert_eq!(f.wire.borrow().started, 4, "after 3 s, not a minute");
    }

    #[test]
    fn a_recorder_process_that_never_says_ready_is_replaced() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = None;

        f.run(31);

        assert_eq!(f.wire.borrow().kills, 1);
        assert_eq!(
            f.recorder.readiness(),
            Readiness::Failed("The recorder process took more than 30 s to be ready.".into())
        );
    }

    #[test]
    fn readiness_says_what_is_wrong_with_the_recorder() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().cannot_spawn = true;
        f.run(1);
        assert_eq!(
            f.recorder.readiness(),
            Readiness::Failed("The recorder process could not be started: no such file.".into())
        );

        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(obs(&[]));
        f.run(1);
        assert_eq!(f.recorder.readiness(), Readiness::NoEncoder);

        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(Event::Ready {
            engine: EngineKind::StandIn,
            version: "0.6.0".into(),
            encoders: Vec::new(),
        });
        f.run(1);
        assert_eq!(f.recorder.readiness(), Readiness::StandIn);
    }

    #[test]
    fn an_engine_that_does_not_start_keeps_its_reason_while_it_is_retried() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(Event::EngineFailed {
            reason: "obs.dll is missing".into(),
        });
        f.run(1);
        f.process_dies();

        f.run(1);

        assert_eq!(
            f.recorder.readiness(),
            Readiness::Failed("The recorder's engine did not start: obs.dll is missing.".into())
        );
    }

    #[test]
    fn nothing_is_started_with_a_recorder_that_cannot_record() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(obs(&[]));
        f.run(1);

        f.start();

        assert_eq!(f.run(1), StartState::Failed);
        assert!(f.files().is_empty());
    }

    #[test]
    fn a_recording_whose_process_dies_ends_and_keeps_its_file() {
        let mut f = Fixture::new();
        f.record();

        f.process_dies();
        assert_eq!(f.run(1), StartState::Failed);

        assert!(f.recorder.stop(), "there is a file to save");
        let file = f.recorder.finished_file().unwrap();
        assert!(mp4::facts(&file).unwrap().fragmented, "as it was left");
        assert_eq!(f.sent(&Command::Stop), 0, "nothing is left to tell");
    }

    #[test]
    fn a_recording_with_no_new_picture_for_ten_seconds_is_over() {
        let mut f = Fixture::new();
        f.record();
        assert_eq!(f.run_recording(30), StartState::Started);

        // The engine goes on answering with the same count.
        assert_eq!(f.run(9), StartState::Started);
        assert_eq!(f.run(1), StartState::Failed);

        assert_eq!(f.wire.borrow().kills, 1);
        assert!(f.recorder.stop());
        assert!(f.recorder.finished_file().is_some());
    }

    #[test]
    fn a_recorder_process_that_stops_answering_while_recording_is_replaced() {
        let mut f = Fixture::new();
        f.record();
        f.wire.borrow_mut().frames = None;

        assert_eq!(f.run(10), StartState::Failed);

        assert_eq!(f.wire.borrow().kills, 1);
    }

    #[test]
    fn under_one_gigabyte_free_stops_the_recording_cleanly() {
        let mut f = Fixture::new();
        f.record();
        f.run_recording(10);

        f.disk.borrow_mut().free = Some(GIB - 1);
        assert_eq!(f.run_recording(5), StartState::Failed);

        assert_eq!(f.sent(&Command::Stop), 1);
        assert_eq!(f.wire.borrow().kills, 0);
        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();
        assert!(!mp4::facts(&file).unwrap().fragmented, "finished cleanly");
        assert_eq!(f.sent(&Command::Stop), 1, "told once");
    }

    #[test]
    fn the_disk_is_looked_at_every_five_seconds_while_recording() {
        let mut f = Fixture::new();
        f.record();

        f.disk.borrow_mut().free = Some(0);
        // The last look was 1 s ago, as the first picture was seen.
        assert_eq!(f.run_recording(3), StartState::Started);
        assert_eq!(f.run_recording(1), StartState::Failed);
    }

    #[test]
    fn nothing_is_started_with_under_one_gigabyte_free() {
        let mut f = Fixture::new();
        f.disk.borrow_mut().free = Some(GIB / 2);
        f.run(1);

        f.start();

        assert_eq!(f.run(2), StartState::Failed);
        assert!(f.files().is_empty());
    }

    #[test]
    fn a_disk_that_cannot_be_read_does_not_stop_a_recording() {
        let mut f = Fixture::new();
        f.disk.borrow_mut().free = None;

        f.record();

        assert_eq!(f.run_recording(20), StartState::Started);
    }

    #[test]
    fn the_pc_is_kept_awake_from_the_first_picture_to_the_stop() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();
        f.run(2);
        assert!(f.disk.borrow().awake.is_empty(), "not yet recording");

        f.wire.borrow_mut().frames = Some(Some(1));
        f.run(1);
        assert_eq!(f.disk.borrow().awake, [true]);
        f.run_recording(30);
        f.recorder.stop();

        assert_eq!(f.disk.borrow().awake, [true, false]);
    }

    #[test]
    fn the_pc_may_sleep_again_when_a_recording_ends_by_itself() {
        let mut f = Fixture::new();
        f.record();

        f.process_dies();
        f.run(1);

        assert_eq!(f.disk.borrow().awake, [true, false]);
    }

    #[test]
    fn a_stop_the_process_never_answers_ends_it_and_hands_the_file_over() {
        let mut f = Fixture::new();
        f.record();
        f.wire.borrow_mut().answers_stop = false;

        assert!(f.recorder.stop());
        // The fake's wait is over at once; the real one takes 40 s.
        let file = f.recorder.finished_file();

        assert_eq!(file, Some(f.files()[0].clone()));
        assert_eq!(f.wire.borrow().kills, 1);
    }

    #[test]
    fn a_test_recording_is_the_process_s_short_recording() {
        let mut f = Fixture::new();
        let short = ShortRecording {
            file: "C:/Temp/test-recording-1.mp4".into(),
            encoder: "obs_nvenc_h264_tex".into(),
            hardware: true,
            facts: mp4::Mp4Facts {
                bytes: 9_000_000,
                duration: Some(Duration::from_secs(5)),
                width: 2560,
                height: 1440,
                video_tracks: 1,
                audio_tracks: 1,
                fragmented: false,
            },
        };
        f.wire.borrow_mut().short = Ok(short.clone());
        f.run(1);

        let file = f.recorder.test_recording();

        assert_eq!(file, Ok(PathBuf::from("C:/Temp/test-recording-1.mp4")));
        assert_eq!(f.recorder.last_test_recording(), Some(&short));
    }

    #[test]
    fn a_test_recording_that_fails_says_why() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().short = Err("The recording did not start: no encoder started".into());
        f.run(1);

        assert_eq!(
            f.recorder.test_recording(),
            Err(TestRecordingError::RecorderFailed {
                detail: "The recording did not start: no encoder started".into()
            })
        );
    }

    #[test]
    fn a_test_recording_is_not_tried_with_a_recorder_that_is_not_ready() {
        let mut f = Fixture::new();

        assert_eq!(
            f.recorder.test_recording(),
            Err(TestRecordingError::RecorderFailed {
                detail: "The recorder is still starting. Try again in a moment.".into()
            })
        );
    }

    #[test]
    fn a_process_ended_by_a_test_recording_is_started_again() {
        let mut f = Fixture::new();
        f.run(1);
        // The short recording timed out and ended the process.
        f.wire.borrow_mut().running = false;

        f.run(4);

        assert_eq!(f.wire.borrow().started, 2);
        assert_eq!(f.recorder.readiness(), Readiness::Ready);
    }
    const NVENC: &str = "obs_nvenc_h264_tex";
    const X264: &str = "obs_x264";

    fn ways(ways: &[(&str, u8)]) -> Vec<(String, u8)> {
        ways.iter().map(|(id, b)| (id.to_string(), *b)).collect()
    }

    #[test]
    fn a_start_names_the_ways_to_record_from_the_quality_the_screen_and_the_encoders() {
        use crate::recorder_process::protocol::Attempt;
        let mut f = Fixture::new();
        f.record();

        let wire = f.wire.borrow();
        let Some(Command::Start { video, .. }) = wire
            .sent
            .iter()
            .find(|command| matches!(command, Command::Start { .. }))
        else {
            panic!("no start was sent");
        };
        // A new install on a 1080p screen: Balanced H.264 at 60, on the
        // card with and without B-frames, then on the processor at 30.
        let card = |b_frames| Attempt {
            encoder: NVENC.into(),
            height: 1080,
            frames_per_second: 60,
            quality: 30,
            top_kbps: 24_357,
            b_frames,
        };
        assert_eq!(
            video.attempts,
            [
                card(2),
                card(0),
                Attempt {
                    encoder: X264.into(),
                    height: 1080,
                    frames_per_second: 30,
                    quality: 30,
                    top_kbps: 14_483,
                    b_frames: 2,
                },
            ]
        );
    }

    #[test]
    fn an_encoder_that_would_not_start_is_left_out_for_thirty_minutes() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().broken = vec![NVENC];
        f.record();
        f.finish();

        f.start();
        f.run_recording(2);
        f.finish();
        // Half an hour on it is tried again.
        f.now += Duration::from_secs(30 * 60);
        f.start();

        assert_eq!(
            f.plans(),
            [
                ways(&[(NVENC, 2), (NVENC, 0), (X264, 2)]),
                ways(&[(X264, 2)]),
                ways(&[(NVENC, 2), (NVENC, 0), (X264, 2)]),
            ]
        );
    }

    #[test]
    fn an_encoder_that_starts_and_encodes_nothing_is_left_out_of_the_next_try() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();
        // No picture for ten seconds, then a new process and a new start.
        f.run(15);

        assert_eq!(
            f.plans(),
            [
                ways(&[(NVENC, 2), (NVENC, 0), (X264, 2)]),
                ways(&[(X264, 2)]),
            ]
        );
    }

    #[test]
    fn an_encoder_that_records_again_is_no_longer_left_out() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().broken = vec![NVENC, X264];
        f.run(1);
        f.start();
        f.run(1);
        // Both failed, so both are tried again; now the card works.
        f.wire.borrow_mut().broken = vec![X264];
        f.wire.borrow_mut().frames = Some(Some(30));
        assert_eq!(f.run(10), StartState::Started);
        f.finish();
        f.start();

        let plans = f.plans();
        assert_eq!(
            plans.last().unwrap(),
            &ways(&[(NVENC, 2), (NVENC, 0)]),
            "{plans:?}"
        );
    }

    #[test]
    fn a_change_of_quality_waits_for_the_recording_in_progress_to_end() {
        use crate::quality::Codec;
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(obs(&[NVENC, "obs_nvenc_hevc_tex", X264]));
        f.choose(Quality::default());
        f.record();

        f.choose(Quality {
            codec: Codec::Hevc,
            frames_per_second: 120,
            ..Quality::default()
        });
        assert_eq!(f.run_recording(5), StartState::Started);

        // Nothing was said to the recorder process about it.
        assert_eq!(f.plans().len(), 1);
        assert_eq!(f.wire.borrow().kills, 0);
        assert_eq!(f.sent(&Command::Stop), 0);

        f.finish();
        f.start();
        let wire = f.wire.borrow();
        let Some(Command::Start { video, .. }) = wire.sent.last() else {
            panic!("no second start");
        };
        assert_eq!(video.attempts[0].encoder, "obs_nvenc_hevc_tex");
        assert_eq!(video.attempts[0].frames_per_second, 120);
    }

    #[test]
    fn choosing_a_quality_again_gives_a_left_out_encoder_a_new_try() {
        use crate::quality::Level;
        let mut f = Fixture::new();
        f.choose(Quality::default());
        f.wire.borrow_mut().broken = vec![NVENC];
        f.record();
        f.finish();

        // Saving the same settings again is no choice.
        f.choose(Quality::default());
        f.start();
        f.run_recording(2);
        f.finish();
        f.choose(Quality {
            level: Level::High,
            ..Quality::default()
        });
        f.start();

        assert_eq!(
            f.plans()[1..],
            [
                ways(&[(X264, 2)]),
                ways(&[(NVENC, 2), (NVENC, 0), (X264, 2)]),
            ]
        );
    }

    #[test]
    fn an_encoder_that_failed_in_two_runs_of_the_app_is_left_out_from_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let memory = dir.path().join("data").join("encoders.json");
        for _run in 0..2 {
            let mut f = Fixture::on_pc(Some(&memory), "32.0.15.6094");
            f.wire.borrow_mut().broken = vec![NVENC];
            f.record();
            // Each of the two runs tried it first.
            assert_eq!(f.plans()[0][0], (NVENC.to_string(), 2));
        }

        let mut third = Fixture::on_pc(Some(&memory), "32.0.15.6094");
        third.record();
        assert_eq!(third.plans(), [ways(&[(X264, 2)])]);

        // A new graphics driver, and it is tried again.
        let mut updated = Fixture::on_pc(Some(&memory), "32.0.15.7000");
        updated.record();
        assert_eq!(updated.plans()[0][0], (NVENC.to_string(), 2));
    }

    #[test]
    fn an_encoder_memory_that_cannot_be_read_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let memory = dir.path().join("encoders.json");
        fs::write(&memory, "not json").unwrap();

        let mut f = Fixture::on_pc(Some(&memory), "32.0.15.6094");
        f.record();

        assert_eq!(f.plans()[0][0], (NVENC.to_string(), 2));
        assert!(fs::read_to_string(&memory).unwrap().contains("32.0.15.6094"));
    }

    #[test]
    fn a_screen_windows_does_not_describe_is_taken_for_1080p() {
        let mut f = Fixture::new();
        f.disk.borrow_mut().screen = None;
        f.record();

        let wire = f.wire.borrow();
        let Some(Command::Start { video, .. }) = wire
            .sent
            .iter()
            .find(|command| matches!(command, Command::Start { .. }))
        else {
            panic!("no start");
        };
        assert_eq!(video.attempts[0].height, 1080);
    }

    #[test]
    fn a_test_recording_is_made_the_way_a_recording_would_be() {
        let mut f = Fixture::new();
        f.run(1);

        let _ = f.recorder.test_recording();

        let wire = f.wire.borrow();
        let asked: Vec<(String, u8)> = wire
            .short_video
            .as_ref()
            .expect("a short recording was asked for")
            .attempts
            .iter()
            .map(|attempt| (attempt.encoder.clone(), attempt.b_frames))
            .collect();
        assert_eq!(asked, ways(&[(NVENC, 2), (NVENC, 0), (X264, 2)]));
    }
}
