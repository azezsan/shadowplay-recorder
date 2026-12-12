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
//! - No encoded picture for 10 s, while a recording starts or runs, is a
//!   stall. The first three in a row each have the recorder process build
//!   its capture again; the fourth replaces the process; from the fifth on
//!   recording is in an error state and is tried again every 5 minutes. A
//!   recording that ran a minute starts that count over.
//! - A recorder process that says its graphics device was lost is replaced
//!   15 s later, when the driver has settled. 5 s after the PC wakes from
//!   sleep the capture is built again.
//! - A recorder process that is ready and says nothing for 90 s is replaced.
//!   Time the app itself was not looking, as while the PC slept, does not
//!   count towards any of these waits.
//! - A recording in progress keeps its file through each of these: the file
//!   is finished where the process still can, and is left in fragments,
//!   which play, where it cannot. The session starts a new recording.
//! - Under 1 GB free on the recordings disk nothing is started, and a
//!   recording is stopped cleanly. Under 10 GB the activity warns, at most
//!   every 6 hours. The disk is looked at every 5 s while recording.
//! - The PC is kept awake while a recording runs, and not while it is
//!   paused.
//! - A paused recording gets no new picture; that is not a stall. The disk
//!   is still looked at.
//! - Each recorder process is told the chosen apps, and when it records
//!   the screen in their place the activity warns and
//!   [`BuiltInRecorder::capture_notice`] says why.
//! - The recorder process is told the sound rows and the game they are for
//!   whenever it comes up and whenever either changes. A change of level or
//!   mute reaches a recording that is running; nothing is restarted for it.
//! - Each start names the ways to record, first to last, planned from the
//!   quality settings, the screen and the encoders the PC has
//!   (`encoders::plan`). An encoder that would not start, or started and
//!   encoded nothing, is left out of the next plans for a while
//!   (`encoders::LeftOut`).
//! - A change of quality is used from the next start. A recording in
//!   progress keeps the quality it began with.
//! - A game whose recording falls behind for a minute (`lighter`) is
//!   recorded one step lighter from its next start. The recording that
//!   fell behind goes on as it began, so nothing of it is lost, and it
//!   leads to one step at most. Other games are recorded as chosen.
//! - Nothing is said on the Status page about a step. The user is told
//!   when a game falls behind and no step is left, or the last one did not
//!   help. That holds until a recording does not fall behind.
//! - A step that has the processor encode is not the fallback notice's
//!   business: the graphics card's encoder did not fail.
//! - Choosing a quality again has every game recorded as chosen again.
//!
//! - Instant replay is kept by the recorder process too, in memory, and
//!   shares the recording's encode. It is asked for when the engine wants
//!   it and the process is ready, counts as kept once encoded pictures go
//!   into it, and is asked for again 15 s after it ended by itself. With
//!   no recording running, 10 s without a picture is a stall like a
//!   recording's. Its memory is capped by `instant_replay::memory_cap`.
//! - A clip is written by the recorder process, one at a time, and given
//!   up after 2 minutes.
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
use crate::instant_replay::{self, Memory};
use crate::lighter::{self, Games, Machine, Outcome, Watch};
use crate::platform::{self, DiskSpace};
use crate::quality::{Quality, Screen};
use crate::recorder::{
    Capabilities, Recorder, RecorderCheck, ReplayLengths, ReplayState, Shot, StartState,
};
use crate::recorder_process::protocol::{
    Capture, Command, EngineKind, Event, FollowedGame, FrameCounts, Kept, ReplayKeep, VideoSettings,
};
use crate::recorder_process::{Notice, RecorderProcess, ShortRecording};
use crate::retention::GIB;
use crate::settings::Settings;
use crate::sound::SoundSettings;
use crate::test_recording::TestRecordingError;
use crate::{mp4, notices, recorder_process};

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
/// How many stalls in a row are answered by building the capture again.
/// The next one replaces the recorder process, and every one after that is
/// the error state.
const REBUILDS: u32 = 3;
/// How long the error state waits before recording is tried again.
const ERROR_RETRY: Duration = Duration::from_secs(300);
/// How long the recorder process may take to build its capture again. It
/// finishes a recording's file first, which alone may take 30 s.
const REBUILT_WITHIN: Duration = Duration::from_secs(45);
/// How long a graphics driver gets to settle after its device was lost.
const DEVICE_SETTLES_IN: Duration = Duration::from_secs(15);
/// How long after the PC woke from sleep the capture is built again.
const REBUILD_AFTER_WAKE: Duration = Duration::from_secs(5);
/// A recorder process that is ready and silent this long is replaced.
const SILENT_FOR: Duration = Duration::from_secs(90);
/// How often a recorder process with nothing to do is asked for a sign of
/// life.
const ASK_EVERY: Duration = Duration::from_secs(10);
/// Two looks further apart than this mean the app was not looking: the PC
/// slept, or the app waited for a file to finish.
const NOT_LOOKING: Duration = Duration::from_secs(5);
/// How long the setup checklist's test recording is.
const TEST_LENGTH: Duration = Duration::from_secs(10);
/// The file beside the encoder memory that keeps each game's steps towards
/// a lighter recording.
const LIGHTER_FILE: &str = "lighter.json";
// Instant replay (#81).
/// The most a plan's encoders may be asked for, in kilobits a second. The
/// plan's ways differ; memory is set aside for the largest.
fn top_kbps(video: &VideoSettings) -> u32 {
    video
        .attempts
        .iter()
        .map(|attempt| attempt.top_kbps)
        .max()
        .unwrap_or(UNPLANNED_KBPS)
}

/// What a plan with no way listed is taken to need: the recorder process
/// then plans a new install's quality itself.
const UNPLANNED_KBPS: u32 = 24_357;

// Instant replay on disk (#82).
#[path = "built_in_ring.rs"]
mod ring;
pub use ring::Disk as ReplayDisk;

// Instant replay (#81).
/// How long after instant replay ended by itself it is asked for again.
const REPLAY_AGAIN_AFTER: Duration = Duration::from_secs(15);
/// Instant replay with no new picture for this long is behind.
const BEHIND_AFTER: Duration = Duration::from_secs(3);
/// How long the recorder process may take to write a clip.
const CLIP_WITHIN: Duration = Duration::from_secs(120);
/// Look back (#89): how long the recorder process may take to say whether
/// the app's own sounds are being recorded. The look-back window waits for
/// it before it opens.
const APP_SOUND_WITHIN: Duration = Duration::from_millis(300);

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
    /// Whether the PC woke from sleep since this was last asked.
    fn woke(&mut self) -> bool;
    /// The PC's memory; `None` if it cannot be read.
    fn memory(&self) -> Option<Memory> {
        None
    }

    // HDR recordings (#88).
    /// Whether the main screen is in Windows HDR now.
    fn screen_in_hdr(&self) -> bool;
}

/// The real PC.
#[derive(Default)]
pub struct ThisPc {
    /// How many wakes from sleep were seen so far.
    wakes: u32,
}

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

    fn woke(&mut self) -> bool {
        let wakes = platform::wakes_from_sleep();
        std::mem::replace(&mut self.wakes, wakes) != wakes
    }

    fn screen_in_hdr(&self) -> bool {
        platform::main_screen_hdr().is_some()
    }

    fn memory(&self) -> Option<Memory> {
        platform::memory()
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
        /// When the first picture was seen.
        since: Duration,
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

// Instant replay (#81).
/// How far instant replay has got in the recorder process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replay {
    /// Not kept. Asked for at `ask_at` if it is wanted.
    Idle { ask_at: Duration },
    /// Asked for at `at`; not answered.
    Asked { at: Duration },
    /// The engine keeps it since `since`; no encoded picture was seen.
    Unconfirmed { since: Duration },
    /// Encoded pictures are going into it.
    Keeping {
        /// When the first picture was seen.
        since: Duration,
        frames: u64,
        /// When `frames` last grew.
        last_picture_at: Duration,
    },
}

/// A clip the recorder process is writing.
struct Clip {
    file: PathBuf,
    asked: Instant,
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
    /// The game the recorder process is to capture. Each process is told
    /// when it is ready, because a new one knows nothing of it.
    follows: Option<FollowedGame>,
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
    /// When the recorder process was told to build its capture again, until
    /// it answers.
    rebuilding: Option<Duration>,
    /// Files of starts that showed no picture, removed once the recorder
    /// process has let go of them.
    scrap: Vec<PathBuf>,
    /// How many stalls came in a row.
    stalls: u32,
    /// The error state: recording is not tried before this time. It lasts
    /// until a recording shows a picture.
    error_until: Option<Duration>,
    /// When the capture is built again after a wake from sleep.
    rebuild_at: Option<Duration>,
    /// When the recorder process last said anything.
    heard_at: Duration,
    /// Why the last start did not work, until one does.
    last_failure: Option<String>,
    /// Why the last recording asked for was given up, until one starts.
    start_trouble: Option<String>,
    /// The engine's last start had the processor encode.
    on_processor: bool,
    /// Why the recorder process gave the game capture up for the game in
    /// front, while it records the screen for that reason.
    capture_trouble: Option<String>,
    /// The apps to record instead of the full screen. Each recorder
    /// process is told when it is ready, as it is told the game.
    apps: Vec<String>,
    /// Why the screen is recorded in place of the chosen apps, while it is.
    capture_notice: Option<String>,
    /// The running recording is paused (#80).
    paused: bool,

    /// The sound rows to record.
    sound: SoundSettings,
    /// The executable name of the game being followed, whose sound the
    /// Game row records.
    game_process: Option<String>,

    /// What came of the screenshots asked for, until the engine takes them
    /// (#83).
    shots: Vec<Shot>,

    // Recording lighter (#85).
    /// Each game's steps towards a lighter recording.
    lighter: Games,
    /// Where `lighter` is kept between runs of the app.
    lighter_file: Option<PathBuf>,
    /// Watches the frame counters of the running recording, or of
    /// instant replay kept without one.
    watch: Watch,
    /// The running recording, or instant replay alone, fell behind, and
    /// what came of it is decided.
    fell_behind: bool,
    /// A step was taken that instant replay is not kept with yet: it is
    /// asked for again after the next saved clip, so nothing kept is lost.
    replay_lighter_due: bool,
    /// The last recording that fell behind had no step left to take.
    no_step_left: bool,
    /// The last start asked for the processor's encoder because of a step.
    processor_by_step: bool,

    /// Why recordings are made without HDR though HDR is chosen, while
    /// that is so (#88). Set while a start is planned.
    no_hdr: std::cell::Cell<Option<notices::NoHdr>>,
    // Instant replay (#81).
    /// What instant replay is to keep; `None` while it is not wanted.
    replay_wanted: Option<ReplayLengths>,
    replay: Replay,
    /// How many times the process was told to stop instant replay and has
    /// not said it did.
    replay_stops_awaited: u32,
    clip: Option<Clip>,
    /// How the last clip went, until the engine asks.
    clip_done: Option<Result<PathBuf, String>>,
    /// Look back (#89): the recorder process's last answer about the app's
    /// own sounds, until it is taken.
    app_sound_recorded: Option<bool>,
    /// The bitrate instant replay was last asked for at its most, in
    /// kilobits a second: what a clip's size is estimated from.
    replay_kbps: u32,

    // Instant replay on disk (#82).
    on_disk: ring::OnDisk,
}

impl BuiltInRecorder<RecorderProcess, ThisPc> {
    /// The recorder that records with the recorder process shipped beside
    /// the running exe.
    pub fn beside_current_exe() -> Self {
        let process = RecorderProcess::beside_current_exe().unwrap_or_else(|e| {
            log::warn!("the app cannot tell where it is installed: {e}");
            RecorderProcess::new(recorder_process::PROGRAM)
        });
        Self::new(process, ThisPc::default())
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

/// Each game's steps towards a lighter recording, as the file at `path`
/// keeps them. None when it is missing or cannot be read.
fn load_lighter(path: &Path) -> Games {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            serde_json::from_str(&text)
                .inspect_err(|e| log::warn!("the games' steps are unreadable, starting over: {e}"))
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
            follows: None,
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
            rebuilding: None,
            scrap: Vec::new(),
            stalls: 0,
            error_until: None,
            rebuild_at: None,
            heard_at: Duration::ZERO,
            last_failure: None,
            start_trouble: None,
            on_processor: false,
            capture_trouble: None,
            apps: Vec::new(),
            capture_notice: None,
            paused: false,

            sound: SoundSettings::default(),
            game_process: None,

            shots: Vec::new(),

            lighter: Games::default(),
            lighter_file: None,
            watch: Watch::default(),
            fell_behind: false,
            replay_lighter_due: false,
            no_step_left: false,
            processor_by_step: false,

            no_hdr: std::cell::Cell::new(None),
            replay_wanted: None,
            replay: Replay::Idle {
                ask_at: Duration::ZERO,
            },
            replay_stops_awaited: 0,
            clip: None,
            clip_done: None,
            app_sound_recorded: None,
            replay_kbps: 0,

            on_disk: ring::OnDisk::default(),
        }
    }

    /// Tells a recorder process that is up which sound rows to record. One
    /// that is not up is told when it says it is ready.
    fn tell_sound(&mut self) {
        if !matches!(self.process, Process::Ready { .. }) {
            return;
        }
        let told = self.link.send(&Command::Sound {
            sound: self.sound.clone(),
            game: self.game_process.clone(),
        });
        if let Err(e) = told {
            log::warn!("could not tell the recorder process the sound rows: {e}");
        }
    }

    /// Keeps what is learnt about encoders that fail in `file`, and starts
    /// from what an earlier run of the app left there.
    pub fn with_memory(mut self, file: PathBuf) -> Self {
        self.left_out = LeftOut::new(load_memory(&file), &self.pc.facts(), self.pc.wall());
        let lighter = file.with_file_name(LIGHTER_FILE);
        self.lighter = load_lighter(&lighter);
        self.lighter_file = Some(lighter);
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

    /// The ways to make the next recording of the game being followed,
    /// first to last.
    fn video(&self) -> VideoSettings {
        self.video_for(self.game_steps())
    }

    /// The ways to make a recording of a game with the steps `game`.
    fn video_for(&self, game: lighter::Game) -> VideoSettings {
        let Process::Ready { encoders, .. } = &self.process else {
            return VideoSettings::default();
        };
        let lightened = game.lightened(&self.quality.unwrap_or_default());
        let screen = self.pc.screen().unwrap_or_else(|| {
            log::warn!("Windows does not say what the screen is; taking it for 1920×1080 at 60");
            Screen::ASSUMED
        });
        let (now, wall) = (self.now, self.pc.wall());
        // HDR (#88). The screen is asked at each start: Windows HDR is
        // switched on and off between games.
        let quality = &lightened.quality;
        let in_hdr = quality.hdr && quality.codec.holds_hdr() && self.pc.screen_in_hdr();
        self.no_hdr.set(match quality.hdr {
            false => None,
            true if !quality.codec.holds_hdr() => Some(notices::NoHdr::H264),
            true if !in_hdr => {
                log::info!("HDR is on and the screen is not in Windows HDR: recording normally");
                Some(notices::NoHdr::Screen)
            }
            true => None,
        });
        let attempts = encoders::plan_for(quality, screen, in_hdr, encoders, |encoder| {
            self.left_out.is_left_out(encoder, now, wall)
                || (lightened.processor && encoders::is_hardware(encoder))
        });
        VideoSettings {
            attempts,
            lighter: lightened.lighter_settings,
        }
    }

    /// The steps of the game being followed. None for no game.
    fn game_steps(&self) -> lighter::Game {
        self.game_process
            .as_deref()
            .map(|process| self.lighter.of(process))
            .unwrap_or_default()
    }

    /// What of this PC decides which steps change a recording.
    fn machine(&self) -> Machine {
        let encoders: &[String] = match &self.process {
            Process::Ready { encoders, .. } => encoders,
            _ => &[],
        };
        Machine {
            screen: self.pc.screen().unwrap_or(Screen::ASSUMED),
            card: encoders.iter().any(|id| encoders::is_hardware(id)),
            processor: encoders
                .iter()
                .any(|id| encoders::card(id) == Some(encoders::Card::Processor)),
        }
    }

    fn save_lighter(&self) {
        let Some(file) = &self.lighter_file else {
            return;
        };
        let saved = serde_json::to_string_pretty(&self.lighter)
            .map_err(io::Error::from)
            .and_then(|text| {
                if let Some(folder) = file.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(file, text)
            });
        if let Err(e) = saved {
            log::warn!("could not keep how lightly each game is recorded: {e}");
        }
    }

    /// Takes one step back for the game being followed when it last fell
    /// behind a day ago or more.
    fn ease(&mut self) {
        let Some(process) = self.game_process.clone() else {
            return;
        };
        let mut game = self.lighter.of(&process);
        let quality = self.quality.unwrap_or_default();
        if !game.ease(self.pc.wall(), &quality, self.machine()) {
            return;
        }
        match game.step {
            Some(step) => log::info!(
                "{} did not make recording fall behind for a day; it is recorded one step \
                 less light again (now: {})",
                self.game,
                step.name()
            ),
            None => log::info!(
                "{} did not make recording fall behind for a day; it is recorded as chosen again",
                self.game
            ),
        }
        self.lighter.keep(&process, game);
        self.save_lighter();
    }

    /// Takes the engine's frame counters of the running recording, and
    /// decides the game's next step when they show a minute of falling
    /// behind. One recording leads to one step at most: the step is not in
    /// use before the next start, so more loss in this one says nothing
    /// about it.
    fn hear_counts(&mut self, counts: FrameCounts) {
        let recording = matches!(self.recording, Recording::Running { .. });
        let replay_alone = matches!(self.recording, Recording::Idle | Recording::Ended { .. })
            && matches!(self.replay, Replay::Keeping { .. });
        if !(recording || replay_alone) || self.paused {
            return;
        }
        let Some(loss) = self.watch.sample(self.now, counts) else {
            return;
        };
        if std::mem::replace(&mut self.fell_behind, true) {
            return;
        }
        let share = loss / 10;
        let Some(process) = self.game_process.clone() else {
            log::info!(
                "recording falls behind: {share}% of the pictures lagged or were skipped for a \
                 minute"
            );
            return;
        };
        let mut game = self.lighter.of(&process);
        let quality = self.quality.unwrap_or_default();
        let outcome = game.fell_behind(loss, self.pc.wall(), &quality, self.machine());
        self.lighter.keep(&process, game);
        self.save_lighter();
        let name = &self.game;
        match outcome {
            Outcome::Stepped(step) => {
                log::info!(
                    "{name} makes recording fall behind: {share}% of the pictures lagged or were \
                     skipped for a minute. From its next recording it is recorded lighter: {}",
                    step.name()
                );
                if self.replay_wanted.is_some() {
                    log::info!("instant replay is kept lighter after the next saved clip");
                    self.replay_lighter_due = true;
                }
            }
            Outcome::DidNotHelp(step) => {
                self.no_step_left = true;
                log::warn!(
                    "{name} still makes recording fall behind ({share}% of the pictures lagged \
                     or were skipped for a minute); recording it lighter ({}) did not help, so \
                     it is not made lighter still",
                    step.name()
                );
            }
            Outcome::NoStepLeft => {
                self.no_step_left = true;
                log::warn!(
                    "{name} still makes recording fall behind ({share}% of the pictures lagged \
                     or were skipped for a minute), and it is already recorded as lightly as \
                     the recorder can"
                );
            }
        }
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

    /// What is wrong with recording now, for the Status page. This is where
    /// the built-in recorder lists a notice (`notices`).
    pub fn notices(&self) -> Vec<notices::Notice> {
        use notices::Notice;
        let mut holding = Vec::new();
        match self.readiness() {
            Readiness::Failed(why) => holding.push(Notice::RecorderDown {
                why: format!("{why} It is being started again."),
            }),
            Readiness::NoEncoder => holding.push(Notice::EncoderFailed {
                why: "The recorder found no video encoder on this PC.".into(),
            }),
            _ => {}
        }
        if self.error_until.is_some() {
            holding.push(Notice::EncoderFailed {
                why: format!(
                    "No picture came out of the encoder. It is tried again every {} minutes.",
                    ERROR_RETRY.as_secs() / 60
                ),
            });
        } else if let Some(why) = &self.start_trouble {
            holding.push(Notice::EncoderFailed { why: why.clone() });
        }
        if self.on_processor && !self.processor_by_step {
            holding.push(Notice::EncoderFallback);
        }
        if self.no_step_left {
            holding.push(Notice::FallingBehind);
        }
        if let Some(why) = &self.capture_trouble {
            holding.push(Notice::CaptureFallback { why: why.clone() });
        }
        if let Some(why) = &self.capture_notice {
            holding.push(Notice::AppsFallback { why: why.clone() });
        }
        if let Some(why) = self.no_hdr.get() {
            holding.push(Notice::NoHdr { why });
        }
        // Instant replay on disk (#82).
        if self.replay_fell_back() {
            holding.push(Notice::InstantReplayInMemory);
        }
        holding
    }

    /// Why the screen is recorded in place of the chosen apps, as a
    /// sentence for the window. `None` while a chosen app is recorded, and
    /// while none is chosen.
    pub fn capture_notice(&self) -> Option<&str> {
        self.capture_notice.as_deref()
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
        let not_looking = now.saturating_sub(self.now) > NOT_LOOKING;
        self.now = now;
        if not_looking {
            self.forgive_the_gap();
        }
        while let Some(notice) = self.link.next(Duration::ZERO) {
            self.hear(notice);
        }
        self.keep_process_running();
        self.rebuild_after_a_wake();
        self.advance_start();
        self.watch_recording();
        self.keep_replay_going();
    }

    // Instant replay (#81).
    /// What the recorder process is asked to keep for `lengths`, with the
    /// memory each may take on this PC.
    fn replay_keep(&mut self, lengths: ReplayLengths, video: VideoSettings) -> ReplayKeep {
        // Asked with the steps as they are now.
        self.replay_lighter_due = false;
        let kbps = top_kbps(&video);
        // On disk (#82): one ring, which the shorter save is read from
        // too.
        let ring = self.ring_ask(kbps, lengths.seconds);
        let memory = self.pc.memory();
        let kept = |seconds: u32| {
            let cap = instant_replay::memory_cap(kbps, seconds, memory);
            if ring.is_none()
                && let Some(fit) = instant_replay::shortened_to(cap, kbps, seconds)
            {
                log::warn!(
                    "this PC's memory holds about {fit} s of instant replay, not the {seconds} s \
                     asked for"
                );
            }
            Kept {
                seconds,
                megabytes: u32::try_from(cap / (1024 * 1024))
                    .unwrap_or(u32::MAX)
                    .max(1),
            }
        };
        ReplayKeep {
            full: kept(lengths.seconds),
            quick: match ring {
                Some(_) => None,
                None => lengths.quick_seconds.map(kept),
            },
            video,
            ring,
        }
    }

    /// Asks the recorder process for instant replay when it is wanted and
    /// not kept, and watches that pictures keep going into it.
    fn keep_replay_going(&mut self) {
        let now = self.now;
        let Some(lengths) = self.replay_wanted else {
            return;
        };
        let recording = !matches!(self.recording, Recording::Idle | Recording::Ended { .. });
        match self.replay {
            Replay::Idle { ask_at } => {
                if now < ask_at
                    || !matches!(self.process, Process::Ready { .. })
                    || self.cannot_record().is_some()
                    || self.rebuilding.is_some()
                    || self.error_until.is_some_and(|until| now < until)
                {
                    return;
                }
                let video = self.video();
                self.replay_kbps = top_kbps(&video);
                let keep = Some(self.replay_keep(lengths, video));
                // One that cannot be sent means the process is going; its
                // exit is heard next.
                if self.link.send(&Command::Replay { keep }).is_ok() {
                    self.replay = Replay::Asked { at: now };
                }
            }
            Replay::Asked { at } if now.saturating_sub(at) >= STARTED_WITHIN => {
                log::warn!(
                    "the recorder process did not answer about instant replay within {} s",
                    STARTED_WITHIN.as_secs()
                );
                self.replay = Replay::Idle {
                    ask_at: now + REPLAY_AGAIN_AFTER,
                };
            }
            Replay::Asked { .. } => {}
            // A recording that shares the encode watches for the stall.
            Replay::Unconfirmed { .. } | Replay::Keeping { .. } if recording || self.paused => {
                match &mut self.replay {
                    Replay::Unconfirmed { since } => *since = now,
                    Replay::Keeping {
                        last_picture_at, ..
                    } if self.paused => *last_picture_at = now,
                    _ => {}
                }
                self.ask_progress();
            }
            Replay::Unconfirmed { since: at }
            | Replay::Keeping {
                last_picture_at: at,
                ..
            } if now.saturating_sub(at) >= NO_PICTURE_FOR => {
                self.replay = Replay::Idle { ask_at: now };
                self.stalled(&format!(
                    "instant replay got no new picture for {} s",
                    NO_PICTURE_FOR.as_secs()
                ));
            }
            Replay::Unconfirmed { .. } | Replay::Keeping { .. } => self.ask_progress(),
        }
    }

    /// A clip was saved. A step taken while instant replay was kept is
    /// applied now, when what it held is safe: it is asked for again with
    /// the lighter settings. A running recording waits for its own end.
    fn clip_saved(&mut self) {
        if !self.replay_lighter_due
            || !matches!(self.recording, Recording::Idle | Recording::Ended { .. })
            || !matches!(self.replay, Replay::Keeping { .. })
        {
            return;
        }
        let Some(lengths) = self.replay_wanted else {
            return;
        };
        let video = self.video();
        self.replay_kbps = top_kbps(&video);
        let keep = Some(self.replay_keep(lengths, video));
        let now = self.now;
        self.replay = match self.link.send(&Command::Replay { keep }) {
            Ok(()) => Replay::Asked { at: now },
            Err(_) => Replay::Idle { ask_at: now },
        };
        // The lighter replay is watched afresh.
        self.fell_behind = false;
        self.watch = Watch::default();
    }

    /// Instant replay is not kept any more, whatever the reason: it is
    /// asked for again at `ask_at`.
    fn replay_ended(&mut self, ask_at: Duration) {
        self.replay = Replay::Idle { ask_at };
    }

    /// The recorder process is gone, and with it what it kept and the clip
    /// it was writing.
    fn replay_lost_its_process(&mut self) {
        self.replay_ended(Duration::ZERO);
        self.replay_stops_awaited = 0;
        // On disk (#82): what the ring holds may still become a clip.
        self.ring_lost_its_process();
        if self.clip.take().is_some() {
            self.clip_done = Some(Err(
                "The recorder process ended while the clip was saved.".into()
            ));
        }
    }

    fn hear_replay_progress(&mut self, frames: Option<u64>) {
        let now = self.now;
        match &mut self.replay {
            // An engine that cannot count is taken at its word.
            Replay::Unconfirmed { .. } if frames != Some(0) => {
                if let Some(lengths) = self.replay_wanted {
                    log::info!("instant replay keeps the last {} s", lengths.seconds);
                }
                self.replay = Replay::Keeping {
                    since: now,
                    frames: frames.unwrap_or(0),
                    last_picture_at: now,
                };
            }
            Replay::Keeping {
                since,
                frames: seen,
                last_picture_at,
            } if frames.is_none_or(|frames| frames > *seen) => {
                *seen = frames.unwrap_or(*seen);
                *last_picture_at = now;
                let healthy = now.saturating_sub(*since) >= HEALTHY_AFTER;
                if healthy && matches!(self.recording, Recording::Idle) {
                    self.stalls = 0;
                    self.error_until = None;
                }
            }
            _ => {}
        }
    }

    /// The app was not looking for a while, so nothing can be held against
    /// the recorder process for that time: its waits start again now.
    fn forgive_the_gap(&mut self) {
        let now = self.now;
        self.heard_at = now;
        self.watch = Watch::default();
        match &mut self.recording {
            Recording::Running {
                last_picture_at, ..
            } => *last_picture_at = now,
            Recording::Starting {
                attempt: Attempt::Asked { at: since, .. } | Attempt::Unconfirmed { since, .. },
                ..
            } => *since = now,
            _ => {}
        }
        if let Some(asked) = &mut self.rebuilding {
            *asked = now;
        }
        match &mut self.replay {
            Replay::Asked { at: since }
            | Replay::Unconfirmed { since }
            | Replay::Keeping {
                last_picture_at: since,
                ..
            } => *since = now,
            Replay::Idle { .. } => {}
        }
    }

    /// Builds the capture again a little after the PC woke from sleep: the
    /// graphics card and the sound devices were away.
    fn rebuild_after_a_wake(&mut self) {
        if self.pc.woke() {
            log::info!(
                "the PC woke from sleep; building the capture again in {} s",
                REBUILD_AFTER_WAKE.as_secs()
            );
            self.rebuild_at = Some(self.now + REBUILD_AFTER_WAKE);
        }
        if self.rebuild_at.is_some_and(|at| self.now >= at) {
            self.rebuild_at = None;
            self.rebuild();
        }
    }

    /// Tells the recorder process to build its capture again. A recording
    /// in progress ends with a finished file; a start is sent again when
    /// the capture is built. Does nothing unless the process is ready.
    fn rebuild(&mut self) {
        if !matches!(self.process, Process::Ready { .. }) || self.rebuilding.is_some() {
            return;
        }
        // A rebuild that cannot be sent means the process is going; its
        // exit is heard next.
        if self.link.send(&Command::Rebuild).is_err() {
            return;
        }
        self.rebuilding = Some(self.now);
        match &mut self.recording {
            Recording::Starting { attempt, .. } => {
                if let Attempt::Asked { file, .. } | Attempt::Unconfirmed { file, .. } = attempt {
                    // Nothing was seen to go into it.
                    self.scrap.push(std::mem::take(file));
                }
                *attempt = Attempt::Waiting;
            }
            Recording::Running { file, .. } => {
                log::warn!("the recording ends for the rebuild; what was recorded is kept");
                self.recording = Recording::Ended {
                    file: std::mem::take(file),
                    stopping: true,
                };
                self.pc.keep_awake(false);
            }
            Recording::Ended { .. } | Recording::Idle => {}
        }
    }

    /// No encoded picture came for 10 s. Answers with the next step of the
    /// ladder: build the capture again, replace the recorder process, or
    /// the error state.
    fn stalled(&mut self, what: &str) {
        self.stalls += 1;
        self.last_failure = Some(what.to_string());
        if self.stalls <= REBUILDS {
            log::warn!(
                "{what}; building the capture again (try {} of {REBUILDS})",
                self.stalls
            );
            return self.rebuild();
        }
        let failing = self.stalls > REBUILDS + 1;
        if failing {
            let retry_at = self.now + ERROR_RETRY;
            self.error_until = Some(retry_at);
            log::error!(
                "{what}, after the capture was built again {REBUILDS} times and the recorder \
                 process replaced; recording is tried again in {} minutes",
                ERROR_RETRY.as_secs() / 60
            );
            // A recording still wanted is tried again then.
            if let Recording::Starting { deadline, .. } = &mut self.recording {
                *deadline = retry_at + START_WINDOW;
            }
        } else {
            log::warn!("{what}; replacing the recorder process");
        }
        self.link.kill();
        self.process_ended(match failing {
            true => "is replaced because it keeps encoding no picture".into(),
            false => "is replaced after building its capture again did not help".into(),
        });
        self.recording_lost_its_process();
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
            Process::Ready { .. }
                if self
                    .rebuilding
                    .is_some_and(|asked| now.saturating_sub(asked) >= REBUILT_WITHIN) =>
            {
                self.replace_process(format!(
                    "did not build its capture again within {} s",
                    REBUILT_WITHIN.as_secs()
                ));
            }
            Process::Ready { .. } if now.saturating_sub(self.heard_at) >= SILENT_FOR => {
                self.replace_process(format!("said nothing for {} s", SILENT_FOR.as_secs()));
            }
            // A sign of life from a process with nothing else to say.
            Process::Ready { .. }
                if self
                    .asked_progress_at
                    .is_none_or(|asked| now.saturating_sub(asked) >= ASK_EVERY) =>
            {
                self.ask_progress();
            }
            _ => {}
        }
    }

    /// Ends the recorder process and has a new one started.
    fn replace_process(&mut self, why: String) {
        self.link.kill();
        self.process_ended(why);
        self.recording_lost_its_process();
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
        self.process_ended_for(why, wait);
    }

    /// Notes that the recorder process is gone, to be started again after
    /// `wait`.
    fn process_ended_for(&mut self, why: String, wait: Duration) {
        self.rebuilding = None;
        self.rebuild_at = None;
        // A new process tries the game capture afresh.
        self.capture_trouble = None;
        self.remove_scrap();
        self.process = Process::Down {
            start_at: self.now + wait,
        };
        log::warn!(
            "the recorder process {why}; starting it again in {} s",
            wait.as_secs()
        );
        self.trouble = Some(format!("The recorder process {why}."));
        // The next one says afresh what it records.
        self.capture_notice = None;
    }

    /// Removes the files of starts that showed no picture.
    fn remove_scrap(&mut self) {
        for file in self.scrap.drain(..) {
            let _ = std::fs::remove_file(file);
        }
    }

    fn hear(&mut self, notice: Notice) {
        let now = self.now;
        self.heard_at = now;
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
                self.tell_the_game();
                // A new process records the full screen until told.
                if !self.apps.is_empty() {
                    self.tell_the_apps();
                }
                self.tell_sound();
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
                hdr,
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
                    if hdr {
                        log::info!("the recording is HDR10");
                    } else if self.quality.is_some_and(|quality| quality.hdr)
                        && self.no_hdr.get().is_none()
                    {
                        // HDR was asked for and no encoder took it.
                        log::warn!("no encoder would record HDR; recording normally");
                        self.no_hdr.set(Some(notices::NoHdr::Encoder));
                    }
                    self.on_processor = !hardware;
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
            Notice::Event(Event::Capture {
                capture,
                reason,
                gave_up,
            }) => {
                let from = match capture {
                    Capture::Game => "the game itself",
                    Capture::Screen => "the screen",
                    Capture::App => "a chosen app",
                };
                // The screen while apps are chosen is not what was asked for.
                if capture == Capture::Screen && !self.apps.is_empty() {
                    log::warn!("recording the screen instead of the chosen apps: {reason}");
                    self.capture_notice = Some(format!(
                        "The screen is recorded instead of the chosen apps: {}.",
                        reason.trim_end_matches('.')
                    ));
                } else {
                    log::info!("the picture comes from {from}: {reason}");
                    self.capture_notice = None;
                }
                self.capture_trouble = gave_up.then(|| reason.trim_end_matches('.').to_string());
            }
            Notice::Event(Event::Stopped { .. } | Event::StopFailed { .. }) => {
                if let Recording::Ended { stopping, .. } = &mut self.recording {
                    *stopping = false;
                }
            }
            Notice::Event(Event::Rebuilt) => {
                if self.rebuilding.take().is_some() {
                    log::info!("the capture was built again");
                }
                self.remove_scrap();
            }
            Notice::Event(Event::RebuildFailed { reason }) => {
                log::warn!("the capture could not be built again: {reason}");
                self.replace_process("could not build its capture again".into());
            }
            Notice::Event(Event::DeviceLost) => {
                log::warn!(
                    "the recorder lost its graphics device; replacing the recorder process in \
                     {} s, when the driver has settled",
                    DEVICE_SETTLES_IN.as_secs()
                );
                self.link.kill();
                self.process_ended_for(
                    "is replaced after its graphics device was lost".into(),
                    DEVICE_SETTLES_IN,
                );
                self.recording_lost_its_process();
            }
            // Hotkeys (#80).
            Notice::Event(Event::Paused { .. }) => {}
            Notice::Event(Event::PauseFailed { reason }) => {
                // Taken as going on: if it is in fact still paused, the
                // watch for new pictures ends it and what there is is kept.
                log::warn!("the recording could not be paused or resumed: {reason}");
                self.set_paused_now(false);
            }
            // Screenshots (#83).
            Notice::Event(Event::Screenshot { file, silent }) => {
                self.shots.push(Shot::Taken { file, silent });
            }
            Notice::Event(Event::ScreenshotFailed { file, reason }) => {
                self.shots.push(Shot::Failed { file, reason });
            }
            // Recording lighter (#85).
            Notice::Event(Event::FrameCounts { counts }) => self.hear_counts(counts),
            // Instant replay (#81).
            Notice::Event(Event::ReplayStarted) => {
                if matches!(self.replay, Replay::Asked { .. }) {
                    self.replay = Replay::Unconfirmed { since: now };
                }
            }
            Notice::Event(Event::ReplayEnded { reason }) => {
                if self.replay_stops_awaited > 0 {
                    // The answer to a stop this recorder asked for.
                    self.replay_stops_awaited -= 1;
                } else if !matches!(self.replay, Replay::Idle { .. }) {
                    log::warn!("instant replay ended: {reason}");
                    self.replay_ended(now + REPLAY_AGAIN_AFTER);
                }
            }
            Notice::Event(Event::ReplayProgress { frames }) => self.hear_replay_progress(frames),
            Notice::Event(Event::ReplaySaved { file }) => {
                if self.clip.take().is_some() {
                    self.clip_done = Some(Ok(file));
                    self.clip_saved();
                }
            }
            Notice::Event(Event::ReplaySaveFailed { reason }) => {
                if self.clip.take().is_some() {
                    self.clip_done = Some(Err(format!(
                        "The recorder could not save the clip: {}.",
                        reason.trim_end_matches('.')
                    )));
                }
            }
            // Look back (#89).
            Notice::Event(Event::AppSound { recorded }) => {
                self.app_sound_recorded = Some(recorded);
            }
            // Instant replay on disk (#82).
            Notice::Event(Event::ReplaySealed) => self.hear_ring_sealed(),
            Notice::Event(Event::ReplayRingFailed { reason }) => self.hear_ring_failed(reason),
        }
    }

    /// Notes whether the running recording is paused. Pictures are expected
    /// again from the moment it goes on.
    fn set_paused_now(&mut self, paused: bool) {
        let now = self.now;
        let Recording::Running {
            last_picture_at, ..
        } = &mut self.recording
        else {
            return;
        };
        *last_picture_at = now;
        // Whatever was counted while paused says nothing of the game.
        self.watch = Watch::default();
        if self.paused != paused {
            self.paused = paused;
            self.pc.keep_awake(!paused);
        }
    }

    /// Tells a recorder process that is ready which game to capture. It
    /// watches for the game's window by itself from then on.
    fn tell_the_game(&mut self) {
        if let (Process::Ready { .. }, Some(game)) = (&self.process, &self.follows) {
            // A process that is gone says so itself.
            let _ = self.link.send(&Command::Follow {
                game: Some(game.clone()),
            });
        }
    }

    /// Tells a recorder process that is ready which apps to record instead
    /// of the full screen.
    fn tell_the_apps(&mut self) {
        if matches!(self.process, Process::Ready { .. }) {
            // A process that is gone says so itself.
            let _ = self.link.send(&Command::Apps {
                apps: self.apps.clone(),
            });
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
                self.error_until = None;
                self.last_failure = None;
                self.start_trouble = None;
                self.recording = Recording::Running {
                    file: std::mem::take(file),
                    since: now,
                    frames: frames.unwrap_or(0),
                    last_picture_at: now,
                    next_disk_check: now + DISK_CHECK_INTERVAL,
                };
                self.pc.keep_awake(true);
                self.watch = Watch::default();
                // A recording that kept up is the end of what was told.
                if !std::mem::take(&mut self.fell_behind) {
                    self.no_step_left = false;
                }
                // An encoder that records is no longer one that fails.
                if let Some(encoder) = &self.encoder
                    && self.left_out.worked(encoder)
                {
                    self.save_memory();
                }
            }
            Recording::Running {
                since,
                frames: seen,
                last_picture_at,
                ..
            } if frames.is_none_or(|frames| frames > *seen) => {
                *seen = frames.unwrap_or(*seen);
                *last_picture_at = now;
                // It records again, so the next stall is a new trouble.
                if now.saturating_sub(*since) >= HEALTHY_AFTER {
                    self.stalls = 0;
                }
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
            let why = self.last_failure.take();
            self.start_trouble = Some(match why {
                Some(why) => format!("The last recording did not start: {why}."),
                None => "The last recording did not start.".into(),
            });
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
                if !matches!(self.process, Process::Ready { .. })
                    || self.rebuilding.is_some()
                    || self.error_until.is_some_and(|until| now < until)
                {
                    return;
                }
                let file = working_name(&self.folder);
                let start = Command::Start {
                    file: file.clone(),
                    video: self.video(),
                };
                self.processor_by_step = self.game_steps().step == Some(lighter::Step::Processor);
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
                self.stalled(&format!(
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
        self.last_failure = Some(reason.trim_end_matches('.').to_string());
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
        self.replay_lost_its_process();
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
        if self.paused {
            *last_picture_at = now;
        }
        if now.saturating_sub(*last_picture_at) >= NO_PICTURE_FOR {
            self.stalled(&format!(
                "the recording got no new picture for {} s",
                NO_PICTURE_FOR.as_secs()
            ));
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

impl<L: ProcessLink, P: Pc> BuiltInRecorder<L, P> {
    /// Takes the quality the settings name. A changed one is used from the
    /// next start: a recording in progress keeps the quality it began with.
    fn choose_quality(&mut self, quality: Quality) {
        match self.quality {
            Some(now) if now == quality => return,
            // Choosing again is also a wish to try every encoder again.
            Some(_) => {
                self.left_out.fresh_choice();
                self.save_memory();
                if self.lighter != Games::default() {
                    self.lighter.fresh_choice();
                    self.save_lighter();
                }
                self.no_step_left = false;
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
        // What a recording lacked is for the next start to find out again;
        // what the choice itself rules out is known now.
        self.no_hdr
            .set((quality.hdr && !quality.codec.holds_hdr()).then_some(notices::NoHdr::H264));
    }
}

impl<L: ProcessLink, P: Pc> Recorder for BuiltInRecorder<L, P> {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            pause: true,
            play_sessions: true,
            game_folders: true,
            screenshots: true,
            instant_replay: true,
        }
    }

    // Instant replay (#81).
    fn keep_replay(&mut self, lengths: Option<ReplayLengths>, now: Duration) {
        if lengths == self.replay_wanted {
            return;
        }
        self.now = now;
        self.replay_wanted = lengths;
        match (lengths, self.replay) {
            (_, Replay::Idle { .. }) => self.replay_ended(Duration::ZERO),
            // Other lengths: the process starts afresh with them.
            (Some(lengths), _) => {
                let video = self.video();
                self.replay_kbps = top_kbps(&video);
                let keep = Some(self.replay_keep(lengths, video));
                self.replay = match self.link.send(&Command::Replay { keep }) {
                    Ok(()) => Replay::Asked { at: now },
                    Err(_) => Replay::Idle { ask_at: now },
                };
            }
            (None, _) => {
                if self.link.send(&Command::Replay { keep: None }).is_ok() {
                    self.replay_stops_awaited += 1;
                }
                self.replay_ended(Duration::ZERO);
                // On disk (#82).
                self.forget_ring();
            }
        }
        self.keep_replay_going();
    }

    fn replay_state(&self) -> ReplayState {
        if self.replay_wanted.is_none() {
            return ReplayState::Off;
        }
        match self.replay {
            Replay::Keeping {
                last_picture_at, ..
            } if !self.paused && self.now.saturating_sub(last_picture_at) >= BEHIND_AFTER => {
                ReplayState::Behind
            }
            Replay::Keeping { since, .. } => ReplayState::Keeping {
                since,
                kbps: self.replay_kbps,
            },
            _ => ReplayState::Starting,
        }
    }

    fn save_replay(&mut self, file: &Path, quick: bool) -> Result<(), String> {
        if !matches!(self.replay, Replay::Keeping { .. }) {
            return Err("Instant replay is still starting.".into());
        }
        if self.clip.is_some() {
            return Err("Still saving the previous clip.".into());
        }
        // On disk (#82): the app reads the clip out of the ring itself.
        if self.in_a_ring() {
            self.save_from_ring(file, quick)?;
        } else {
            let save = Command::SaveReplay {
                file: file.to_path_buf(),
                quick,
            };
            self.link
                .send(&save)
                .map_err(|_| "The recorder process is not running.".to_string())?;
        }
        self.clip_done = None;
        self.clip = Some(Clip {
            file: file.to_path_buf(),
            asked: Instant::now(),
        });
        Ok(())
    }

    /// Hears the recorder process first, so that a clip is also finished
    /// while the engine is not stepping, as when the app quits.
    fn saved_replay(&mut self) -> Option<Result<PathBuf, String>> {
        while self.clip.is_some()
            && let Some(notice) = self.link.next(Duration::ZERO)
        {
            self.hear(notice);
        }
        // On disk (#82).
        self.look_at_the_reading();
        if let Some(clip) = self
            .clip
            .take_if(|clip| clip.asked.elapsed() >= CLIP_WITHIN)
        {
            // What there is of it is not a clip.
            let _ = std::fs::remove_file(&clip.file);
            self.clip_done = Some(Err(format!(
                "The recorder did not finish the clip within {} s.",
                CLIP_WITHIN.as_secs()
            )));
        }
        self.clip_done.take()
    }

    // Instant replay on disk (#82).
    fn leftover_replays(&mut self) -> Vec<crate::recorder::LeftoverReplay> {
        self.leftover_rings()
    }

    fn recover_replay(&mut self, leftover: &crate::recorder::LeftoverReplay, file: &Path) {
        self.recover_ring(leftover, file);
    }

    fn discard_replay(&mut self, leftover: &crate::recorder::LeftoverReplay) {
        crate::replay_disk::remove_ring(&leftover.ring);
    }

    fn recovered_replay(&mut self) -> Option<Result<PathBuf, String>> {
        self.recovered_ring()
    }

    fn set_paused(&mut self, paused: bool) -> bool {
        if !matches!(self.recording, Recording::Running { .. })
            || self.link.send(&Command::Pause { paused }).is_err()
        {
            return false;
        }
        self.set_paused_now(paused);
        true
    }

    fn is_paused(&self) -> bool {
        self.paused && matches!(self.recording, Recording::Running { .. })
    }

    // Screenshots (#83).
    /// The recorder process takes it from whichever capture gives the
    /// picture just now. Nothing else is sent, so nothing about the capture
    /// changes for it.
    fn take_screenshot(&mut self, file: &Path) -> Result<(), String> {
        if !matches!(self.process, Process::Ready { .. }) {
            return Err("the recorder is not ready".into());
        }
        let file = file.to_path_buf();
        self.link
            .send(&Command::Screenshot { file })
            .map_err(|e| format!("the recorder could not be asked: {e}"))
    }

    fn shots(&mut self) -> Vec<Shot> {
        std::mem::take(&mut self.shots)
    }

    // Look back (#89).
    /// OBS writes a recording in pieces, so its file can be read while it
    /// grows.
    fn recording_file(&self) -> Option<PathBuf> {
        match &self.recording {
            Recording::Running { file, .. } => Some(file.clone()),
            _ => None,
        }
    }

    /// Asks the recorder process and waits a moment for its answer. With
    /// no answer the app's sounds are taken as recorded: a silent look
    /// back is better than one heard in the recording.
    fn hears_the_app(&mut self) -> bool {
        self.app_sound_recorded = None;
        if self.link.send(&Command::AppSound).is_err() {
            return true;
        }
        let asked = Instant::now();
        while self.app_sound_recorded.is_none() {
            let left = APP_SOUND_WITHIN.saturating_sub(asked.elapsed());
            match self.link.next(left) {
                Some(notice) => self.hear(notice),
                None => break,
            }
        }
        self.app_sound_recorded.take().unwrap_or(true)
    }

    fn setup_checks(&self) -> &'static [RecorderCheck] {
        &[RecorderCheck::BuiltIn]
    }

    fn apply_settings(&mut self, settings: &Settings) {
        if self.sound != settings.sound {
            self.sound = settings.sound.clone();
            self.tell_sound();
        }
        let apps = settings.apps_to_record();
        if apps != self.apps {
            self.apps = apps.to_vec();
            if self.apps.is_empty() {
                self.capture_notice = None;
            }
            self.tell_the_apps();
        }
        self.choose_quality(settings.quality);
        // Instant replay on disk (#82).
        self.choose_kept_in(settings.instant_replay.kept_in);
    }

    fn follow(&mut self, game: &GameIdentity) {
        self.game = game.name.to_string();
        self.follows = Some(FollowedGame::of(game));
        self.tell_the_game();
        let process = Some(game.process.to_string());
        if self.game_process != process {
            self.game_process = process;
            self.tell_sound();
            // What was told was about the other game.
            self.no_step_left = false;
        }
    }

    fn set_recordings_folder(&mut self, folder: &Path) {
        self.folder = folder.to_path_buf();
    }

    fn start(&mut self, _since: SystemTime, now: Duration) {
        self.now = now;
        self.stopped = None;
        self.paused = false;
        if !self.has_room() {
            log::warn!("not recording: the recordings disk has no room");
            self.recording = Recording::Idle;
            return;
        }
        self.ease();
        // In the error state the start waits for the next try.
        let from = self.error_until.map_or(now, |until| until.max(now));
        self.recording = Recording::Starting {
            deadline: from + START_WINDOW,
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
        // As chosen: the test is of the PC, not of a game.
        let video = self.video_for(lighter::Game::default());
        let recording = self.link.record_for(file, video, TEST_LENGTH);
        // Instant replay (#81): what the process said about it meanwhile
        // was not heard, so it is asked for again.
        if !matches!(self.replay, Replay::Idle { .. }) {
            self.replay_lost_its_process();
        }
        let recording = recording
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
        answers_rebuild: bool,
        pause_fails: bool,
        /// What it answers a screenshot with. `None` is no answer.
        on_screenshot: Option<Result<bool, &'static str>>,
        /// Whether a recording is encoded by the graphics card.
        hardware: bool,
        short: Result<ShortRecording, String>,
        /// The encoders that will not start.
        broken: Vec<&'static str>,
        /// What the last short recording was asked for.
        short_video: Option<VideoSettings>,
        /// How long the last test recording was asked to be.
        short_length: Option<Duration>,
        /// The frame counters it sends after each progress.
        counts: Option<FrameCounts>,
        /// No encoder will record HDR.
        no_hdr: bool,
        /// What the process keeps for instant replay.
        keeping: Option<ReplayKeep>,
        answers_replay: bool,
        /// What it answers about instant replay's pictures when asked for
        /// progress while it keeps one.
        replay_frames: Option<u64>,
        on_save: OnSave,
        /// Look back (#89): what it says of the app's own sounds. `None`
        /// is no answer.
        app_sound: Option<bool>,

        // Instant replay on disk (#82).
        /// Why it cannot keep a ring file, if it cannot.
        ring_fails: Option<&'static str>,
        /// The ring file it keeps.
        ring: Option<PathBuf>,
        answers_seal: bool,
    }

    /// What the fake recorder process does when told to save a clip.
    #[derive(Clone, PartialEq)]
    enum OnSave {
        /// Writes the clip and says so.
        Saves,
        Fails(&'static str),
        Silent,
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
                wire.keeping = None;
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
                        let mut hdr = false;
                        for attempt in &video.attempts {
                            if attempt.hdr && wire.no_hdr {
                                continue;
                            }
                            if works(&attempt.encoder) {
                                started = Some(attempt.encoder.clone());
                                hdr = attempt.hdr;
                                break;
                            }
                            if !failed.contains(&&attempt.encoder) {
                                failed.push(&attempt.encoder);
                            }
                        }
                        for encoder in failed {
                            wire.notices.push_back(Notice::Event(Event::EncoderFailed {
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
                                    hardware: wire.hardware && encoders::is_hardware(&encoder),
                                    encoder,
                                    hdr,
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
                Command::Progress => {
                    let frames = wire.frames;
                    wire.notices
                        .extend(frames.map(|frames| Notice::Event(Event::Progress { frames })));
                    let counts = wire.counts.map(|counts| Event::FrameCounts { counts });
                    if wire.keeping.is_some() {
                        // After the recording's, as the process sends them.
                        wire.notices.extend(counts.map(Notice::Event));
                        let frames = wire.replay_frames;
                        Some(Event::ReplayProgress { frames })
                    } else {
                        counts
                    }
                }
                Command::Replay { .. } if !wire.answers_replay => None,
                // On disk (#82): a real ring of twenty made-up seconds,
                // as the recorder process makes one.
                Command::Replay { keep: Some(keep) } if keep.ring.is_some() => {
                    let ask = keep.ring.as_ref().unwrap();
                    match wire.ring_fails {
                        Some(reason) => Some(Event::ReplayRingFailed {
                            reason: reason.into(),
                        }),
                        None => {
                            write_ring(&ask.file, keep.full.seconds);
                            wire.ring = Some(ask.file.clone());
                            wire.keeping = Some(keep.clone());
                            Some(Event::ReplayStarted)
                        }
                    }
                }
                Command::SealReplay if !wire.answers_seal => None,
                Command::SealReplay => Some(Event::ReplaySealed),
                Command::Replay { keep } => {
                    // The process removes a ring it is told to stop.
                    if let Some(ring) = wire.ring.take() {
                        crate::replay_disk::remove_ring(&ring);
                    }
                    wire.keeping = keep.clone();
                    Some(match keep {
                        Some(_) => Event::ReplayStarted,
                        None => Event::ReplayEnded {
                            reason: "stopped".into(),
                        },
                    })
                }
                Command::SaveReplay { file, .. } => match wire.on_save.clone() {
                    OnSave::Saves => {
                        fs::write(file, normal(30, 2048)).unwrap();
                        Some(Event::ReplaySaved { file: file.clone() })
                    }
                    OnSave::Fails(reason) => Some(Event::ReplaySaveFailed {
                        reason: reason.into(),
                    }),
                    OnSave::Silent => None,
                },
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
                Command::Follow { .. } | Command::Shutdown | Command::Apps { .. } => None,
                Command::Rebuild if !wire.answers_rebuild => None,
                Command::Rebuild => {
                    // As the recorder process does: the file is finished
                    // first, then the capture is built.
                    if let Some(file) = wire.recording.take() {
                        fs::write(&file, normal(60, 4096)).unwrap();
                        wire.notices
                            .push_back(Notice::Event(Event::Stopped { file }));
                    }
                    if wire.keeping.take().is_some() {
                        wire.notices.push_back(Notice::Event(Event::ReplayEnded {
                            reason: "the capture is built again".into(),
                        }));
                    }
                    Some(Event::Rebuilt)
                }
                Command::Pause { paused } => Some(match wire.pause_fails {
                    true => Event::PauseFailed {
                        reason: "the output would not pause".into(),
                    },
                    false => Event::Paused { paused: *paused },
                }),
                Command::Sound { .. } => None,
                Command::AppSound => wire.app_sound.map(|recorded| Event::AppSound { recorded }),
                Command::Screenshot { file } => wire.on_screenshot.map(|taken| match taken {
                    Ok(silent) => {
                        fs::write(file, b"a picture").unwrap();
                        Event::Screenshot {
                            file: file.clone(),
                            silent,
                        }
                    }
                    Err(reason) => Event::ScreenshotFailed {
                        file: file.clone(),
                        reason: reason.into(),
                    },
                }),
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
            length: Duration,
        ) -> Result<ShortRecording, String> {
            self.0.borrow_mut().short_video = Some(video);
            self.0.borrow_mut().short_length = Some(length);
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
        /// The PC woke from sleep and nobody asked yet.
        woke: bool,
        /// How many seconds the time of day has moved on.
        later: u64,
        /// The screen is in Windows HDR.
        in_hdr: bool,
        /// How many times the screen was asked whether it is in HDR.
        asked_hdr: u32,
        memory: Option<Memory>,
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
            1_000_600 + self.0.borrow().later
        }

        fn woke(&mut self) -> bool {
            std::mem::take(&mut self.0.borrow_mut().woke)
        }

        fn screen_in_hdr(&self) -> bool {
            let mut disk = self.0.borrow_mut();
            disk.asked_hdr += 1;
            disk.in_hdr
        }

        fn memory(&self) -> Option<Memory> {
            self.0.borrow().memory
        }
    }

    struct Fixture {
        recorder: BuiltInRecorder<FakeLink, FakePc>,
        wire: Rc<RefCell<Wire>>,
        disk: Rc<RefCell<Disk>>,
        folder: tempfile::TempDir,
        now: Duration,
        /// Where rings go, outside the recordings folder (#82).
        ring_folder: tempfile::TempDir,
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
                answers_rebuild: true,
                pause_fails: false,
                on_screenshot: Some(Ok(false)),
                hardware: true,
                short: Err("not set up".into()),
                broken: Vec::new(),
                short_video: None,
                short_length: None,
                counts: None,
                no_hdr: false,
                keeping: None,
                answers_replay: true,
                replay_frames: Some(0),
                on_save: OnSave::Saves,
                app_sound: Some(false),
                ring_fails: None,
                ring: None,
                answers_seal: true,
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
                woke: false,
                later: 0,
                in_hdr: false,
                asked_hdr: 0,
                memory: None,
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
                ring_folder: tempfile::tempdir().unwrap(),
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

        /// Each time the recorder process was told the sound rows: the
        /// rows, and the game they are for.
        fn sound_told(&self) -> Vec<(SoundSettings, Option<String>)> {
            let wire = self.wire.borrow();
            wire.sent
                .iter()
                .filter_map(|command| match command {
                    Command::Sound { sound, game } => Some((sound.clone(), game.clone())),
                    _ => None,
                })
                .collect()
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

        assert_eq!(f.sent(&Command::Rebuild), 1, "the capture is built again");
        assert_eq!(f.wire.borrow().kills, 0, "by the same process");
        f.wire.borrow_mut().frames = Some(Some(3));
        assert_eq!(f.run(5), StartState::Started);
        assert_eq!(f.files().len(), 2);
    }

    #[test]
    fn the_file_of_a_start_that_showed_no_picture_is_removed() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();
        f.run(10);
        let first = f.files()[0].clone();
        assert!(first.exists());
        // The start after the rebuild writes nothing, whatever its name.
        f.wire.borrow_mut().on_start = OnStart::Silent;

        f.run(2);

        assert_eq!(f.sent(&Command::Rebuild), 1);
        assert!(!first.exists());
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
    fn each_recorder_process_is_told_which_game_to_capture() {
        let mut f = Fixture::new();
        let follow = |process: &str| Command::Follow {
            game: Some(FollowedGame {
                process: process.into(),
                sure: true,
            }),
        };

        // The game was followed before a recorder process was up.
        f.run(1);
        assert_eq!(f.sent(&follow("deadlock.exe")), 1);

        // A new one knows nothing of the game.
        f.process_dies();
        f.run(10);
        assert_eq!(f.sent(&follow("deadlock.exe")), 2);

        // Another game, with the process up: told at once.
        f.recorder.follow(&GameIdentity {
            name: "Elden Ring".into(),
            process: "eldenring.exe".into(),
            steam_app_id: None,
        });
        assert_eq!(f.sent(&follow("eldenring.exe")), 1);
    }

    fn apps_mode(apps: &[&str]) -> Settings {
        Settings {
            capture_mode: crate::settings::CaptureMode::Apps,
            chosen_apps: apps.iter().map(|app| app.to_string()).collect(),
            ..Settings::default()
        }
    }

    fn apps(apps: &[&str]) -> Command {
        Command::Apps {
            apps: apps.iter().map(|app| app.to_string()).collect(),
        }
    }

    #[test]
    fn each_recorder_process_is_told_the_chosen_apps() {
        let mut f = Fixture::new();
        let chosen = apps(&["notepad.exe", "Code.exe"]);

        // Chosen before a recorder process was up.
        f.recorder
            .apply_settings(&apps_mode(&["notepad.exe", "Code.exe"]));
        f.run(1);
        assert_eq!(f.sent(&chosen), 1);

        // The same settings again say nothing new.
        f.recorder
            .apply_settings(&apps_mode(&["notepad.exe", "Code.exe"]));
        assert_eq!(f.sent(&chosen), 1);

        // A new process knows nothing of them.
        f.process_dies();
        f.run(10);
        assert_eq!(f.sent(&chosen), 2);

        // A change with the process up is told at once.
        f.recorder.apply_settings(&apps_mode(&["notepad.exe"]));
        assert_eq!(f.sent(&apps(&["notepad.exe"])), 1);
    }

    #[test]
    fn full_screen_tells_the_recorder_process_of_no_apps() {
        let mut f = Fixture::new();
        f.run(1);
        // Full screen from the start: a new process is told nothing.
        assert_eq!(f.sent(&apps(&[])), 0);

        f.recorder.apply_settings(&apps_mode(&["notepad.exe"]));
        // Back to the full screen, the apps staying chosen.
        f.recorder.apply_settings(&Settings {
            chosen_apps: vec!["notepad.exe".into()],
            ..Settings::default()
        });

        assert_eq!(f.sent(&apps(&[])), 1);
        // Apps mode with no app chosen is the full screen too.
        f.recorder.apply_settings(&apps_mode(&[]));
        assert_eq!(f.sent(&apps(&[])), 1);
    }

    #[test]
    fn the_screen_in_place_of_the_chosen_apps_is_a_notice_saying_why() {
        let mut f = Fixture::new();
        f.recorder.apply_settings(&apps_mode(&["notepad.exe"]));
        f.run(1);
        let capture = |capture, reason: &str| {
            Notice::Event(Event::Capture {
                capture,
                reason: reason.into(),
                gave_up: false,
            })
        };
        assert_eq!(f.recorder.capture_notice(), None);

        let why = "the chosen app gave no picture for two seconds (notepad.exe)";
        f.wire
            .borrow_mut()
            .notices
            .push_back(capture(Capture::Screen, why));
        f.run(1);
        assert_eq!(
            f.recorder.capture_notice(),
            Some(
                "The screen is recorded instead of the chosen apps: the chosen app gave no \
                 picture for two seconds (notepad.exe)."
            )
        );
        // The Status page is given the same sentence.
        assert_eq!(notices(&f), [f.recorder.capture_notice().unwrap()]);

        // The app has a picture again.
        f.wire
            .borrow_mut()
            .notices
            .push_back(capture(Capture::App, "the chosen app in front is recorded"));
        f.run(1);
        assert_eq!(f.recorder.capture_notice(), None);
        assert!(notices(&f).is_empty());
    }

    #[test]
    fn the_screen_is_no_notice_while_no_app_is_chosen() {
        let mut f = Fixture::new();
        f.run(1);

        f.wire
            .borrow_mut()
            .notices
            .push_back(Notice::Event(Event::Capture {
                capture: Capture::Screen,
                reason: "the game is not in front".into(),
                gave_up: false,
            }));
        f.run(1);
        assert_eq!(f.recorder.capture_notice(), None);

        // And a notice goes when the apps do.
        f.recorder.apply_settings(&apps_mode(&["notepad.exe"]));
        f.wire
            .borrow_mut()
            .notices
            .push_back(Notice::Event(Event::Capture {
                capture: Capture::Screen,
                reason: "no chosen app is in front".into(),
                gave_up: false,
            }));
        f.run(1);
        assert!(f.recorder.capture_notice().is_some());
        f.recorder.apply_settings(&Settings::default());
        assert_eq!(f.recorder.capture_notice(), None);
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

        assert_eq!(f.sent(&Command::Rebuild), 1, "the capture is built again");
        assert_eq!(f.wire.borrow().kills, 0);
        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();
        assert!(
            !mp4::facts(&file).unwrap().fragmented,
            "the file was finished before the rebuild"
        );
        assert_eq!(f.sent(&Command::Stop), 0, "the rebuild stopped it");
    }

    #[test]
    fn a_new_recording_starts_once_the_capture_is_built_again() {
        let mut f = Fixture::new();
        f.record();
        f.run_recording(30);
        assert_eq!(f.run(10), StartState::Failed);
        f.recorder.stop();
        let first = f.recorder.finished_file().unwrap();

        f.start();
        f.wire.borrow_mut().frames = Some(Some(7));

        assert_eq!(f.run(3), StartState::Started);
        assert_eq!(f.files().len(), 2);
        assert!(first.exists(), "the first part is kept");
    }

    #[test]
    fn a_recorder_process_that_stops_answering_while_recording_is_replaced() {
        let mut f = Fixture::new();
        f.record();
        f.wire.borrow_mut().frames = None;
        f.wire.borrow_mut().answers_rebuild = false;

        assert_eq!(f.run(10), StartState::Failed);
        assert_eq!(f.wire.borrow().kills, 0, "it is asked to rebuild first");
        f.run(43);
        assert_eq!(f.wire.borrow().kills, 0);
        f.run(3);

        assert_eq!(f.wire.borrow().kills, 1, "45 s without the rebuild");
        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();
        assert!(mp4::facts(&file).unwrap().fragmented, "as it was left");
    }

    #[test]
    fn a_capture_that_cannot_be_built_again_costs_the_process() {
        let mut f = Fixture::new();
        f.record();
        f.wire.borrow_mut().answers_rebuild = false;
        f.run(10);

        let failed = Event::RebuildFailed {
            reason: "an output is still active".into(),
        };
        f.wire.borrow_mut().notices.push_back(Notice::Event(failed));
        f.run(1);

        assert_eq!(f.wire.borrow().kills, 1);
    }

    /// The notices the recorder lists, in words.
    fn notices(f: &Fixture) -> Vec<String> {
        f.recorder
            .notices()
            .iter()
            .map(notices::Notice::text)
            .collect()
    }

    const NO_PICTURE: &str = "Recording is not working. No picture came out of the encoder. It \
                              is tried again every 5 minutes.";

    #[test]
    fn no_picture_leads_to_three_rebuilds_then_a_new_process_then_the_error_state() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();

        // A stall every 10 s or so: 3 rebuilds by the first 40 s.
        assert_eq!(f.run(40), StartState::Starting);
        assert_eq!(f.sent(&Command::Rebuild), 3);
        assert_eq!(f.wire.borrow().kills, 0);
        assert_eq!(f.files().len(), 4);

        // The fourth stall replaces the process.
        f.run(10);
        assert_eq!(f.wire.borrow().kills, 1);
        assert_eq!(f.sent(&Command::Rebuild), 3);
        assert!(!notices(&f).contains(&NO_PICTURE.to_string()));

        // The fifth is the error state.
        assert_eq!(f.run(20), StartState::Starting);
        assert_eq!(f.files().len(), 5);
        assert_eq!(f.wire.borrow().kills, 2);
        assert!(notices(&f).contains(&NO_PICTURE.to_string()));
    }

    #[test]
    fn the_error_state_tries_again_every_five_minutes() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();
        f.run(70);
        assert_eq!(f.files().len(), 5, "in the error state");

        // Entered about a minute in: nothing for 5 minutes from then.
        f.run(280);
        assert_eq!(f.files().len(), 5);
        assert_eq!(f.sent(&Command::Rebuild), 3);
        f.run(25);
        assert_eq!(f.files().len(), 6, "one try");

        // That try showed no picture either.
        f.run(280);
        assert_eq!(f.files().len(), 6);
        assert_eq!(f.run(40), StartState::Starting);
        assert_eq!(f.files().len(), 7, "and one more 5 minutes later");

        // The next one works.
        assert_eq!(f.run_recording(330), StartState::Started);
        assert_eq!(f.files().len(), 8);
        assert!(notices(&f).is_empty(), "{:?}", notices(&f));
    }

    #[test]
    fn a_start_asked_for_in_the_error_state_waits_for_the_next_try() {
        let mut f = Fixture::new();
        f.run(1);
        f.start();
        f.run(70);
        // The match ended meanwhile.
        f.recorder.stop();
        assert_eq!(f.run(100), StartState::Failed);
        let tried = f.files().len();

        // The next match starts two minutes before the next try.
        f.start();
        assert_eq!(f.run_recording(100), StartState::Starting);
        assert_eq!(f.files().len(), tried, "not tried before its time");

        assert_eq!(f.run_recording(100), StartState::Started);
    }

    #[test]
    fn a_recording_that_ran_a_minute_starts_the_count_of_stalls_over() {
        let mut f = Fixture::new();
        f.record();

        for _ in 0..5 {
            assert_eq!(f.run_recording(61), StartState::Started);
            assert_eq!(f.run(10), StartState::Failed);
            f.recorder.stop();
            f.recorder.finished_file();
            f.start();
            {
                let mut wire = f.wire.borrow_mut();
                let frames = wire.frames.flatten().unwrap_or(0);
                wire.frames = Some(Some(frames + 60));
            }
            assert_eq!(f.run(3), StartState::Started);
        }

        assert_eq!(f.sent(&Command::Rebuild), 5, "each one a first stall");
        assert_eq!(f.wire.borrow().kills, 0);
        assert!(notices(&f).is_empty());
    }

    #[test]
    fn a_lost_graphics_device_replaces_the_process_after_fifteen_seconds() {
        let mut f = Fixture::new();
        f.record();
        f.run_recording(5);

        f.wire
            .borrow_mut()
            .notices
            .push_back(Notice::Event(Event::DeviceLost));
        assert_eq!(f.run(1), StartState::Failed);

        assert_eq!(f.wire.borrow().kills, 1);
        f.run(14);
        assert_eq!(f.wire.borrow().started, 1, "the driver gets time to settle");
        f.run(1);
        assert_eq!(f.wire.borrow().started, 2);
        // The recording keeps its file, in the fragments it was left in.
        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();
        assert!(mp4::facts(&file).unwrap().fragmented);
    }

    #[test]
    fn a_wake_from_sleep_builds_the_capture_again_after_five_seconds() {
        let mut f = Fixture::new();
        f.record();
        f.run_recording(5);

        f.disk.borrow_mut().woke = true;
        assert_eq!(f.run_recording(5), StartState::Started);
        assert_eq!(f.sent(&Command::Rebuild), 0);
        assert_eq!(f.run_recording(1), StartState::Failed);

        assert_eq!(f.sent(&Command::Rebuild), 1);
        assert!(f.recorder.stop());
        let file = f.recorder.finished_file().unwrap();
        assert!(!mp4::facts(&file).unwrap().fragmented, "a finished file");
        assert_eq!(f.wire.borrow().kills, 0);
    }

    #[test]
    fn a_ready_recorder_process_that_says_nothing_for_ninety_seconds_is_replaced() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().frames = None;
        f.run(1);

        f.run(89);
        assert_eq!(f.wire.borrow().kills, 0);
        f.run(1);

        assert_eq!(f.wire.borrow().kills, 1);
        f.wire.borrow_mut().frames = Some(Some(0));
        f.run(4);
        assert_eq!(f.wire.borrow().started, 2);
    }

    #[test]
    fn a_recorder_process_with_nothing_to_do_is_asked_for_a_sign_of_life() {
        let mut f = Fixture::new();

        f.run(600);

        assert_eq!(f.wire.borrow().kills, 0);
        assert_eq!(f.sent(&Command::Progress), 60, "every 10 s");
    }

    #[test]
    fn time_the_app_was_not_looking_is_not_held_against_the_recorder() {
        let mut f = Fixture::new();
        f.record();
        f.run_recording(5);

        // The PC slept for an hour.
        f.now += Duration::from_secs(3600);
        assert_eq!(f.run_recording(3), StartState::Started);

        assert_eq!(f.wire.borrow().kills, 0);
        assert_eq!(f.sent(&Command::Rebuild), 0);
    }

    #[test]
    fn a_recorder_process_that_is_down_is_a_notice() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().cannot_spawn = true;

        f.run(1);

        assert_eq!(
            notices(&f),
            [
                "Nothing can be recorded right now. The recorder process could not be started: \
              no such file. It is being started again."
            ]
        );
    }

    #[test]
    fn a_recording_given_up_is_a_notice_until_one_starts() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().on_start = OnStart::Fails("no encoder started");
        f.run(1);
        f.start();
        f.run(121);
        f.run(400);

        assert_eq!(
            notices(&f),
            ["Recording is not working. The last recording did not start: no encoder started."]
        );

        f.wire.borrow_mut().on_start = OnStart::Starts;
        f.wire.borrow_mut().frames = Some(Some(2));
        f.start();
        assert_eq!(f.run(3), StartState::Started);
        assert!(notices(&f).is_empty());
    }

    #[test]
    fn a_game_recorded_from_the_screen_because_its_capture_was_given_up_is_a_notice() {
        let mut f = Fixture::new();
        f.run(1);
        let capture = |reason: &str, gave_up| {
            Notice::Event(Event::Capture {
                capture: Capture::Screen,
                reason: reason.into(),
                gave_up,
            })
        };

        // Alt+Tab is no trouble.
        let away = capture("the game is not in front", false);
        f.wire.borrow_mut().notices.push_back(away);
        f.run(1);
        assert!(notices(&f).is_empty());

        let gave_up = capture("the game capture did not attach to the game", true);
        f.wire.borrow_mut().notices.push_back(gave_up);
        f.run(1);
        assert_eq!(
            notices(&f),
            [
                "The screen is recorded instead of the game itself: the game capture did not \
              attach to the game."
            ]
        );

        // Another game, or this one closed.
        let away = capture("no game is followed", false);
        f.wire.borrow_mut().notices.push_back(away);
        f.run(1);
        assert!(notices(&f).is_empty());
    }

    #[test]
    fn the_processor_encoding_is_a_notice() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().hardware = false;

        f.record();

        assert_eq!(notices(&f), [notices::Notice::EncoderFallback.text()]);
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
    fn a_test_recording_lasts_ten_seconds() {
        let mut f = Fixture::new();
        f.run(1);

        let _ = f.recorder.test_recording();

        assert_eq!(f.wire.borrow().short_length, Some(Duration::from_secs(10)));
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

    #[test]
    fn a_recorder_process_that_comes_up_is_told_the_sound_rows_and_the_game() {
        let mut f = Fixture::new();

        f.run(1);

        assert_eq!(
            f.sound_told(),
            [(SoundSettings::default(), Some("deadlock.exe".to_string()))]
        );
    }

    #[test]
    fn a_changed_level_or_mute_reaches_a_recording_without_restarting_it() {
        let mut f = Fixture::new();
        f.record();
        let mut settings = Settings::default();
        settings.sound.rows[1].level = 150;
        settings.sound.rows[2].muted = true;

        f.recorder.apply_settings(&settings);

        assert_eq!(f.sound_told().last().unwrap().0, settings.sound);
        assert_eq!(f.sent(&Command::Stop), 0);
        assert_eq!(f.files().len(), 1, "the one recording goes on");
        assert_eq!(f.run_recording(2), StartState::Started);
    }

    #[test]
    fn settings_that_leave_the_sound_rows_alone_are_not_told_again() {
        let mut f = Fixture::new();
        f.run(1);

        f.recorder.apply_settings(&Settings {
            stop_delay_seconds: 30,
            ..Settings::default()
        });

        assert_eq!(f.sound_told().len(), 1);
    }

    #[test]
    fn another_game_moves_the_game_row_to_it() {
        let mut f = Fixture::new();
        f.run(1);

        f.recorder.follow(&GameIdentity {
            name: "Hades".into(),
            process: "Hades.exe".into(),
            steam_app_id: None,
        });

        assert_eq!(
            f.sound_told().last().unwrap().1.as_deref(),
            Some("Hades.exe")
        );
    }

    #[test]
    fn a_recorder_process_started_again_is_told_the_sound_rows_again() {
        let mut f = Fixture::new();
        let mut settings = Settings::default();
        settings.sound.remove_microphone_noise = true;
        f.recorder.apply_settings(&settings);
        f.run(1);

        f.process_dies();
        f.run(5);

        let told = f.sound_told();
        assert_eq!(told.len(), 2);
        assert_eq!(told[1].0, settings.sound);
    }

    #[test]
    fn a_paused_recording_is_not_taken_for_one_that_stalled() {
        let mut f = Fixture::new();
        f.record();
        assert!(f.recorder.capabilities().pause);

        assert!(f.recorder.set_paused(true));
        assert!(f.recorder.is_paused());
        // No new picture for a minute.
        assert_eq!(f.run(60), StartState::Started);
        assert_eq!(f.wire.borrow().kills, 0);

        assert!(f.recorder.set_paused(false));
        assert!(!f.recorder.is_paused());
        assert_eq!(f.run_recording(20), StartState::Started);
        assert_eq!(f.sent(&Command::Pause { paused: true }), 1);
        assert_eq!(f.sent(&Command::Pause { paused: false }), 1);
        assert_eq!(f.files().len(), 1, "one file all along");
    }

    #[test]
    fn a_resumed_recording_that_gets_no_picture_has_stalled() {
        let mut f = Fixture::new();
        f.record();
        f.recorder.set_paused(true);
        f.run(60);

        f.recorder.set_paused(false);

        assert_eq!(f.run(9), StartState::Started);
        assert_eq!(f.run(2), StartState::Failed);
    }

    #[test]
    fn the_pc_may_sleep_while_a_recording_is_paused() {
        let mut f = Fixture::new();
        f.record();

        f.recorder.set_paused(true);
        f.run(2);
        f.recorder.set_paused(false);
        f.run_recording(2);
        f.recorder.stop();

        assert_eq!(f.disk.borrow().awake, [true, false, true, false]);
    }

    #[test]
    fn a_paused_recording_is_still_stopped_when_the_disk_fills_up() {
        let mut f = Fixture::new();
        f.record();
        f.recorder.set_paused(true);

        f.disk.borrow_mut().free = Some(GIB / 2);

        assert_eq!(f.run(6), StartState::Failed);
        assert_eq!(f.sent(&Command::Stop), 1);
        assert!(!f.recorder.is_paused());
    }

    #[test]
    fn a_pause_the_engine_refuses_leaves_the_recording_going() {
        let mut f = Fixture::new();
        f.record();
        f.wire.borrow_mut().pause_fails = true;

        f.recorder.set_paused(true);
        f.run_recording(1);

        assert!(!f.recorder.is_paused());
        assert_eq!(f.run_recording(20), StartState::Started);
    }

    #[test]
    fn nothing_is_paused_while_nothing_records() {
        let mut f = Fixture::new();
        f.run(1);

        assert!(!f.recorder.set_paused(true));
        assert!(!f.recorder.is_paused());
        assert_eq!(f.sent(&Command::Pause { paused: true }), 0);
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
            hdr: false,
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
                    hdr: false,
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
        f.run(1);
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
        assert!(
            fs::read_to_string(&memory)
                .unwrap()
                .contains("32.0.15.6094")
        );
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

    // Screenshots (#83).

    #[test]
    fn a_screenshot_is_taken_while_nothing_records_and_no_game_is_attached_to_for_it() {
        let mut f = Fixture::new();
        f.run(1);
        let file = f.folder.path().join("shot.png");
        let sent_before = f.wire.borrow().sent.len();

        assert_eq!(f.recorder.take_screenshot(&file), Ok(()));
        assert_eq!(f.recorder.shots(), [], "not before the process answered");
        f.run(1);

        assert_eq!(
            f.recorder.shots(),
            [Shot::Taken {
                file: file.clone(),
                silent: false
            }]
        );
        assert_eq!(f.recorder.shots(), [], "told once");
        // The one thing asked of the recorder process was the screenshot:
        // no start, and no word about which game to capture.
        let asked: Vec<_> = f.wire.borrow().sent[sent_before..]
            .iter()
            .filter(|command| **command != Command::Progress)
            .cloned()
            .collect();
        assert_eq!(asked, [Command::Screenshot { file }]);
        assert!(f.recorder.capabilities().screenshots);
    }

    #[test]
    fn a_screenshot_during_a_recording_leaves_the_recording_going() {
        let mut f = Fixture::new();
        f.record();
        let file = f.folder.path().join("shot.png");

        f.recorder.take_screenshot(&file).unwrap();

        assert_eq!(f.run_recording(3), StartState::Started);
        assert_eq!(f.recorder.shots().len(), 1);
        assert_eq!(f.sent(&Command::Stop), 0);
    }

    #[test]
    fn a_screenshot_is_not_asked_of_a_recorder_process_that_is_not_up() {
        let mut f = Fixture::new();
        let file = f.folder.path().join("shot.png");

        // Before the first tick nothing runs.
        assert_eq!(
            f.recorder.take_screenshot(&file),
            Err("the recorder is not ready".into())
        );
        f.run(1);

        assert_eq!(f.sent(&Command::Screenshot { file }), 0);
        assert_eq!(f.recorder.shots(), []);
    }

    #[test]
    fn a_screenshot_that_fails_says_why_and_one_in_a_recording_of_every_sound_is_silent() {
        let mut f = Fixture::new();
        f.run(1);
        let (a, b) = (f.folder.path().join("a.png"), f.folder.path().join("b.png"));

        f.wire.borrow_mut().on_screenshot = Some(Err("there is no picture to take"));
        f.recorder.take_screenshot(&a).unwrap();
        f.wire.borrow_mut().on_screenshot = Some(Ok(true));
        f.recorder.take_screenshot(&b).unwrap();
        f.run(1);

        assert_eq!(
            f.recorder.shots(),
            [
                Shot::Failed {
                    file: a,
                    reason: "there is no picture to take".into()
                },
                Shot::Taken {
                    file: b,
                    silent: true
                }
            ]
        );
    }

    // Recording lighter (#85).

    impl Fixture {
        /// The recording runs for `seconds`, with `lost` of every 60
        /// pictures a second lagging.
        fn run_losing(&mut self, seconds: u64, lost: u64) {
            for _ in 0..seconds {
                {
                    let mut wire = self.wire.borrow_mut();
                    let mut counts = wire.counts.unwrap_or_default();
                    counts.rendered += 60;
                    counts.encoded += 60;
                    counts.lagged += lost;
                    wire.counts = Some(counts);
                }
                self.run_recording(1);
            }
        }

        /// A recording of 90 s that loses `lost` of every 60 pictures.
        fn record_losing(&mut self, lost: u64) {
            self.record();
            self.run_losing(90, lost);
            self.finish();
        }

        /// What each start asked for: the first attempt's encoder, its
        /// frames a second, and whether lighter settings were asked for.
        fn starts(&self) -> Vec<(String, u32, bool)> {
            let wire = self.wire.borrow();
            wire.sent
                .iter()
                .filter_map(|command| match command {
                    Command::Start { video, .. } => {
                        let first = video.attempts.first().expect("a way to record");
                        Some((
                            first.encoder.clone(),
                            first.frames_per_second,
                            video.lighter,
                        ))
                    }
                    _ => None,
                })
                .collect()
        }

        fn falling_behind_is_told(&self) -> bool {
            self.recorder
                .notices()
                .contains(&notices::Notice::FallingBehind)
        }
    }

    fn start(encoder: &str, frames_per_second: u32, lighter: bool) -> (String, u32, bool) {
        (encoder.to_string(), frames_per_second, lighter)
    }

    #[test]
    fn a_game_that_falls_behind_is_recorded_lighter_from_its_next_recording() {
        let mut f = Fixture::new();
        f.record();

        f.run_losing(300, 30);

        // The recording that fell behind goes on as it began.
        assert_eq!(f.starts(), vec![start(NVENC, 60, false)]);
        assert_eq!(f.sent(&Command::Stop), 0);
        assert_eq!(f.sent(&Command::Rebuild), 0);
        assert_eq!(f.recorder.start_state(f.now), StartState::Started);
        assert!(!f.falling_behind_is_told());

        f.finish();
        f.record();

        // One step, however long the first recording fell behind.
        assert_eq!(f.starts()[1], start(NVENC, 60, true));
    }

    #[test]
    fn instant_replay_alone_that_falls_behind_is_kept_lighter_after_the_next_saved_clip() {
        let mut f = Fixture::replaying();
        let lighter = |f: &Fixture| -> Vec<bool> {
            f.replay_commands()
                .iter()
                .flatten()
                .map(|keep| keep.video.lighter)
                .collect()
        };

        for _ in 0..300 {
            {
                let mut wire = f.wire.borrow_mut();
                let mut counts = wire.counts.unwrap_or_default();
                counts.rendered += 60;
                counts.encoded += 60;
                counts.lagged += 30;
                wire.counts = Some(counts);
            }
            f.run_replay(1);
        }

        // What is kept is not thrown away for the step.
        assert_eq!(lighter(&f), [false]);

        f.recorder.save_replay(&f.clip(), false).unwrap();
        assert!(matches!(f.recorder.saved_replay(), Some(Ok(_))));
        f.run_replay(1);

        // Kept lighter from the next saved clip on, and recorded lighter
        // too.
        assert_eq!(lighter(&f), [false, true]);
        f.run_replay(3);
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
        f.record();
        assert_eq!(f.starts(), vec![start(NVENC, 60, true)]);
    }

    #[test]
    fn a_recording_that_keeps_up_changes_nothing() {
        let mut f = Fixture::new();

        // A twentieth of the pictures lag: under the tenth that counts.
        f.record_losing(3);
        f.record();

        assert_eq!(f.starts()[1], start(NVENC, 60, false));
    }

    #[test]
    fn under_a_minute_of_falling_behind_changes_nothing() {
        let mut f = Fixture::new();
        f.record();

        f.run_losing(35, 30);
        f.run_losing(60, 0);
        f.run_losing(35, 30);
        f.finish();
        f.record();

        assert_eq!(f.starts()[1], start(NVENC, 60, false));
    }

    #[test]
    fn each_recording_that_falls_behind_takes_the_next_step() {
        let mut f = Fixture::new();

        // Each step helps: the loss goes down by a third or more.
        f.record_losing(45);
        f.record_losing(30);
        f.record_losing(18);
        f.record();

        assert_eq!(
            f.starts(),
            vec![
                start(NVENC, 60, false),
                start(NVENC, 60, true),
                // On a 1080p screen at 60, 30 frames a second comes next.
                start(NVENC, 30, true),
                start(X264, 30, true),
            ]
        );
        // Every way listed for the last one is the processor's.
        assert_eq!(f.plans()[3], ways(&[(X264, 2)]));
    }

    #[test]
    fn another_game_is_recorded_as_chosen() {
        let mut f = Fixture::new();
        f.record_losing(30);

        f.recorder.follow(&GameIdentity {
            name: "Another".into(),
            process: "another.exe".into(),
            ..DEADLOCK
        });
        f.record();
        f.finish();
        f.recorder.follow(&DEADLOCK);
        f.record();

        assert_eq!(
            f.starts(),
            vec![
                start(NVENC, 60, false),
                start(NVENC, 60, false),
                start(NVENC, 60, true),
            ]
        );
    }

    #[test]
    fn the_user_is_told_only_when_no_step_is_left() {
        let mut f = Fixture::new();
        for lost in [45, 30, 18] {
            f.record_losing(lost);
            assert!(!f.falling_behind_is_told(), "told at {lost} of 60 lost");
        }

        // Recorded by the processor at 30 frames a second, and still behind.
        f.record();
        f.run_losing(90, 10);

        assert!(f.falling_behind_is_told());
        // The processor encodes because of a step, not because the
        // graphics card's encoder failed.
        assert!(
            !f.recorder
                .notices()
                .contains(&notices::Notice::EncoderFallback)
        );
        assert_eq!(f.sent(&Command::Stop), 3);

        // It holds until a recording keeps up.
        f.finish();
        f.record();
        assert!(f.falling_behind_is_told());
        f.run_losing(90, 0);
        f.finish();
        f.record();
        assert!(!f.falling_behind_is_told());
    }

    #[test]
    fn stepping_stops_and_the_user_is_told_when_a_step_did_not_help() {
        let mut f = Fixture::new();
        f.record_losing(30);
        assert!(!f.falling_behind_is_told());

        // Lighter settings, and as much is lost as before.
        f.record();
        f.run_losing(90, 30);

        assert!(f.falling_behind_is_told());
        f.finish();
        f.record_losing(30);
        f.record();
        let starts = f.starts();
        assert_eq!(starts.len(), 4);
        assert!(starts[1..].iter().all(|way| *way == start(NVENC, 60, true)));
    }

    #[test]
    fn a_quiet_day_eases_one_step() {
        let mut f = Fixture::new();
        f.record_losing(45);
        f.record_losing(30);

        // Most of a day later it is still at its second step.
        f.disk.borrow_mut().later = 23 * 60 * 60;
        f.record();
        f.finish();
        f.disk.borrow_mut().later = 25 * 60 * 60;
        f.record();
        f.finish();
        // Only one step for that day.
        f.record();
        f.finish();
        f.disk.borrow_mut().later = 50 * 60 * 60;
        f.record();

        assert_eq!(
            f.starts()[2..],
            [
                start(NVENC, 30, true),
                start(NVENC, 60, true),
                start(NVENC, 60, true),
                start(NVENC, 60, false),
            ]
        );
    }

    #[test]
    fn a_paused_recording_is_not_watched() {
        let mut f = Fixture::new();
        f.record();

        // Half a minute behind on each side of a pause in which the
        // counters go on as badly.
        f.run_losing(30, 30);
        assert!(f.recorder.set_paused(true));
        f.run_losing(60, 30);
        assert!(f.recorder.set_paused(false));
        f.run_losing(30, 30);
        f.finish();
        f.record();

        assert_eq!(f.starts()[1], start(NVENC, 60, false));
    }

    #[test]
    fn the_steps_are_kept_between_runs_of_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let memory = dir.path().join("encoders.json");
        let mut f = Fixture::on_pc(Some(&memory), "32.0.15.6094");
        f.record_losing(30);

        let mut next_run = Fixture::on_pc(Some(&memory), "32.0.15.6094");
        next_run.record();

        assert_eq!(next_run.starts(), vec![start(NVENC, 60, true)]);
        assert!(
            fs::read_to_string(dir.path().join("lighter.json"))
                .unwrap()
                .contains("deadlock.exe")
        );
    }

    #[test]
    fn choosing_a_quality_again_records_every_game_as_chosen() {
        let mut f = Fixture::new();
        f.choose(Quality::default());
        f.record_losing(30);

        f.choose(Quality {
            level: crate::quality::Level::High,
            ..Quality::default()
        });
        f.record();

        assert_eq!(f.starts()[1], start(NVENC, 60, false));
    }

    #[test]
    fn a_test_recording_is_made_as_chosen_whatever_the_game_s_steps() {
        let mut f = Fixture::new();
        f.record_losing(30);

        let _ = f.recorder.test_recording();

        let wire = f.wire.borrow();
        let asked = wire.short_video.as_ref().expect("a short recording");
        assert!(!asked.lighter);
    }

    // HDR recordings (#88).

    use crate::quality::Codec;

    const HEVC: &str = "obs_nvenc_hevc_tex";

    /// A recorder on a PC whose card encodes H.264 and HEVC, with HDR
    /// chosen for `codec`, on a screen that is in Windows HDR or not.
    fn hdr_fixture(codec: Codec, in_hdr: bool) -> Fixture {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(obs(&[NVENC, HEVC, X264]));
        f.disk.borrow_mut().in_hdr = in_hdr;
        f.choose(Quality {
            codec,
            hdr: true,
            ..Quality::default()
        });
        f
    }

    /// The ways the first start named, as (encoder, HDR) pairs.
    fn hdr_asked(f: &Fixture) -> Vec<(String, bool)> {
        let wire = f.wire.borrow();
        wire.sent
            .iter()
            .find_map(|command| match command {
                Command::Start { video, .. } => Some(
                    video
                        .attempts
                        .iter()
                        .map(|attempt| (attempt.encoder.clone(), attempt.hdr))
                        .collect(),
                ),
                _ => None,
            })
            .expect("a start was sent")
    }

    #[test]
    fn with_hdr_on_and_the_screen_in_windows_hdr_a_recording_is_asked_for_as_hdr() {
        let mut f = hdr_fixture(Codec::Hevc, true);

        f.record();

        assert_eq!(hdr_asked(&f)[0], (HEVC.to_string(), true));
        assert!(notices(&f).is_empty());
    }

    #[test]
    fn with_hdr_on_and_the_screen_not_in_windows_hdr_a_recording_is_normal_with_a_notice() {
        let mut f = hdr_fixture(Codec::Hevc, false);
        // Nothing to say before a recording: the screen may yet change.
        f.run(1);
        assert!(notices(&f).is_empty());

        f.record();

        assert!(hdr_asked(&f).iter().all(|(_, hdr)| !hdr));
        assert_eq!(
            notices(&f),
            ["HDR is on, and the recording is made without it: the screen is not in Windows HDR."]
        );
    }

    #[test]
    fn h264_with_hdr_on_records_normally_and_says_so() {
        let mut f = hdr_fixture(Codec::H264, true);
        let said = "HDR is on, and recordings are made without it: H.264 cannot hold HDR. \
                    Choose HEVC or AV1 on the Quality page.";
        // Said as soon as it is chosen.
        assert_eq!(notices(&f), [said]);

        f.record();

        assert_eq!(hdr_asked(&f)[0], (NVENC.to_string(), false));
        assert!(hdr_asked(&f).iter().all(|(_, hdr)| !hdr));
        assert_eq!(notices(&f), [said]);
    }

    #[test]
    fn an_encoder_that_will_not_record_hdr_records_normally_with_a_notice() {
        let mut f = hdr_fixture(Codec::Hevc, true);
        f.wire.borrow_mut().no_hdr = true;

        f.record();

        assert_eq!(f.recorder.encoder.as_deref(), Some(HEVC));
        assert_eq!(
            notices(&f),
            ["HDR is on, and the recording is made without it: the encoder would not record HDR."]
        );
        // It recorded, so it is not left out.
        f.finish();
        f.start();
        f.run(2);
        assert_eq!(f.plans()[1][0], (HEVC.to_string(), 2));
    }

    #[test]
    fn the_hdr_notice_goes_when_hdr_is_switched_off_or_a_recording_is_hdr() {
        let mut f = hdr_fixture(Codec::Hevc, false);
        f.record();
        assert_eq!(notices(&f).len(), 1);
        f.finish();

        // The screen is put in Windows HDR: the next recording is HDR.
        f.disk.borrow_mut().in_hdr = true;
        f.start();
        f.run(2);
        assert!(notices(&f).is_empty());
        f.finish();

        // H.264 is chosen, then HDR is switched off.
        f.choose(Quality {
            codec: Codec::H264,
            hdr: true,
            ..Quality::default()
        });
        assert_eq!(notices(&f).len(), 1);
        f.choose(Quality::default());
        assert!(notices(&f).is_empty());
    }

    #[test]
    fn the_screen_is_not_asked_about_hdr_while_hdr_is_off() {
        let mut f = Fixture::new();
        f.disk.borrow_mut().in_hdr = true;

        f.record();

        assert_eq!(f.disk.borrow().asked_hdr, 0);
        assert!(hdr_asked(&f).iter().all(|(_, hdr)| !hdr));
    }

    // Instant replay (#81).

    const FIVE_MINUTES: ReplayLengths = ReplayLengths {
        seconds: 300,
        quick_seconds: None,
    };

    impl Fixture {
        /// Instant replay asked for and kept, with pictures going into it.
        fn replaying() -> Self {
            let mut f = Self::new();
            f.run(1);
            f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
            f.run_replay(3);
            assert!(matches!(
                f.recorder.replay_state(),
                ReplayState::Keeping { .. }
            ));
            f
        }

        /// Pictures keep going into instant replay for `seconds`.
        fn run_replay(&mut self, seconds: u64) {
            for _ in 0..seconds {
                {
                    let mut wire = self.wire.borrow_mut();
                    wire.replay_frames = Some(wire.replay_frames.unwrap_or(0) + 60);
                }
                self.run(1);
            }
        }

        /// What the recorder process was told about instant replay.
        fn replay_commands(&self) -> Vec<Option<ReplayKeep>> {
            let wire = self.wire.borrow();
            wire.sent
                .iter()
                .filter_map(|command| match command {
                    Command::Replay { keep } => Some(keep.clone()),
                    _ => None,
                })
                .collect()
        }

        fn clip(&self) -> PathBuf {
            self.folder.path().join(".clip.mp4")
        }
    }

    #[test]
    fn instant_replay_is_asked_for_with_its_length_and_the_memory_it_may_take() {
        let mut f = Fixture::new();
        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        assert_eq!(f.recorder.replay_state(), ReplayState::Starting);
        assert_eq!(f.replay_commands(), []);

        // The process comes up, and is asked.
        f.run(2);

        // A new install's plan tops out at 24 357 kbps, and sound takes
        // 192: 920.6 million bytes at the worst, a quarter more, and 64 MB.
        let asked = f.replay_commands();
        let [Some(keep)] = asked.as_slice() else {
            panic!("asked {asked:?}");
        };
        assert_eq!(
            keep.full,
            Kept {
                seconds: 300,
                megabytes: 1161,
            }
        );
        assert_eq!(keep.quick, None);
        // The ways to encode are a recording's.
        let ways: Vec<_> = keep
            .video
            .attempts
            .iter()
            .map(|attempt| (attempt.encoder.as_str(), attempt.b_frames))
            .collect();
        assert_eq!(
            ways,
            [
                ("obs_nvenc_h264_tex", 2),
                ("obs_nvenc_h264_tex", 0),
                ("obs_x264", 2)
            ]
        );
    }

    #[test]
    fn instant_replay_is_kept_once_pictures_go_into_it() {
        let mut f = Fixture::new();
        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);

        // The engine says it keeps, and no picture has been encoded.
        f.run(4);
        assert_eq!(f.recorder.replay_state(), ReplayState::Starting);

        f.wire.borrow_mut().replay_frames = Some(30);
        f.run(1);
        assert_eq!(
            f.recorder.replay_state(),
            ReplayState::Keeping {
                since: f.now,
                kbps: 24_357,
            }
        );
    }

    #[test]
    fn instant_replay_takes_at_most_a_quarter_of_the_pc_s_memory() {
        let mut f = Fixture::new();
        f.disk.borrow_mut().memory = Some(Memory {
            total: 2 * GIB,
            free: 2 * GIB,
        });

        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        f.run(2);

        let kept = f.replay_commands()[0].clone().unwrap();
        assert_eq!(kept.full.megabytes, 512);
    }

    #[test]
    fn the_shorter_save_is_kept_beside_the_long_one() {
        let mut f = Fixture::new();
        let lengths = ReplayLengths {
            seconds: 300,
            quick_seconds: Some(30),
        };

        f.recorder.keep_replay(Some(lengths), f.now);
        f.run(2);

        // 92.06 million bytes at the worst, a quarter more, and 64 MB:
        // 182 182 301 bytes.
        let kept = f.replay_commands()[0].clone().unwrap();
        assert_eq!(
            kept.quick,
            Some(Kept {
                seconds: 30,
                megabytes: 173,
            })
        );
    }

    #[test]
    fn a_clip_is_written_by_the_recorder_process() {
        let mut f = Fixture::replaying();
        let clip = f.clip();

        assert_eq!(f.recorder.save_replay(&clip, false), Ok(()));

        assert_eq!(
            f.sent(&Command::SaveReplay {
                file: clip.clone(),
                quick: false,
            }),
            1
        );
        assert_eq!(f.recorder.saved_replay(), Some(Ok(clip.clone())));
        assert!(clip.exists());
        // Told once.
        assert_eq!(f.recorder.saved_replay(), None);
    }

    #[test]
    fn a_clip_the_recorder_process_cannot_write_says_why() {
        let mut f = Fixture::replaying();
        f.wire.borrow_mut().on_save = OnSave::Fails("the muxer would not start");

        f.recorder.save_replay(&f.clip(), false).unwrap();

        assert_eq!(
            f.recorder.saved_replay(),
            Some(Err(
                "The recorder could not save the clip: the muxer would not start.".into()
            ))
        );
    }

    #[test]
    fn nothing_is_saved_before_instant_replay_is_kept() {
        let mut f = Fixture::new();
        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        f.run(3);

        let refused = f.recorder.save_replay(&f.clip(), false);

        assert_eq!(refused, Err("Instant replay is still starting.".into()));
        assert_eq!(f.recorder.saved_replay(), None);
    }

    #[test]
    fn one_clip_is_written_at_a_time() {
        let mut f = Fixture::replaying();
        f.wire.borrow_mut().on_save = OnSave::Silent;
        f.recorder.save_replay(&f.clip(), false).unwrap();

        let second = f.recorder.save_replay(&f.clip(), true);

        assert_eq!(second, Err("Still saving the previous clip.".into()));
        assert_eq!(f.recorder.saved_replay(), None);
    }

    #[test]
    fn a_clip_being_written_when_the_recorder_process_dies_is_a_failed_save() {
        let mut f = Fixture::replaying();
        f.wire.borrow_mut().on_save = OnSave::Silent;
        f.recorder.save_replay(&f.clip(), false).unwrap();

        f.process_dies();
        f.run(1);

        assert_eq!(
            f.recorder.saved_replay(),
            Some(Err(
                "The recorder process ended while the clip was saved.".into()
            ))
        );
    }

    #[test]
    fn a_new_recorder_process_is_asked_for_instant_replay_again() {
        let mut f = Fixture::replaying();

        f.process_dies();
        f.run(1);
        assert_eq!(f.recorder.replay_state(), ReplayState::Starting);
        // The new one is up 3 s later.
        f.run(5);

        assert_eq!(f.replay_commands().len(), 2);
    }

    #[test]
    fn instant_replay_that_ends_by_itself_is_asked_for_again_after_fifteen_seconds() {
        let mut f = Fixture::replaying();
        {
            let mut wire = f.wire.borrow_mut();
            wire.keeping = None;
            wire.notices.push_back(Notice::Event(Event::ReplayEnded {
                reason: "the encoder gave up".into(),
            }));
        }

        f.run(14);
        assert_eq!(f.recorder.replay_state(), ReplayState::Starting);
        assert_eq!(f.replay_commands().len(), 1);
        f.run(3);

        assert_eq!(f.replay_commands().len(), 2);
    }

    #[test]
    fn instant_replay_no_longer_wanted_is_dropped() {
        let mut f = Fixture::replaying();

        f.recorder.keep_replay(None, f.now);
        f.run(20);

        assert_eq!(f.recorder.replay_state(), ReplayState::Off);
        assert_eq!(f.replay_commands().len(), 2);
        assert_eq!(f.replay_commands()[1], None);
    }

    #[test]
    fn instant_replay_dropped_and_wanted_again_at_once_starts_afresh() {
        let mut f = Fixture::replaying();

        f.recorder.keep_replay(None, f.now);
        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        f.run_replay(3);

        assert_eq!(f.replay_commands().len(), 3);
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
    }

    #[test]
    fn another_length_starts_instant_replay_afresh() {
        let mut f = Fixture::replaying();
        let longer = ReplayLengths {
            seconds: 600,
            quick_seconds: None,
        };

        f.recorder.keep_replay(Some(longer), f.now);

        assert_eq!(f.recorder.replay_state(), ReplayState::Starting);
        assert_eq!(f.replay_commands()[1].clone().unwrap().full.seconds, 600);
    }

    #[test]
    fn instant_replay_with_no_new_picture_is_behind_and_then_built_again() {
        let mut f = Fixture::replaying();

        // The count stops growing.
        f.run(3);
        assert_eq!(f.recorder.replay_state(), ReplayState::Behind);
        assert_eq!(f.sent(&Command::Rebuild), 0);
        f.run(7);

        assert_eq!(f.sent(&Command::Rebuild), 1);
        // And asked for again once the capture is built.
        f.run(2);
        assert_eq!(f.replay_commands().len(), 2);
    }

    #[test]
    fn a_recording_starts_and_stops_beside_instant_replay() {
        let mut f = Fixture::replaying();

        f.start();
        f.wire.borrow_mut().frames = Some(Some(30));
        f.run_replay(2);
        assert_eq!(f.recorder.start_state(f.now), StartState::Started);
        assert!(f.recorder.stop());
        assert!(f.recorder.finished_file().is_some());
        f.run_replay(2);

        // Asked once, and never told to stop.
        assert_eq!(f.replay_commands().len(), 1);
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
    }

    #[test]
    fn a_paused_recording_does_not_make_instant_replay_behind() {
        let mut f = Fixture::replaying();
        f.start();
        f.wire.borrow_mut().frames = Some(Some(30));
        f.run_replay(2);

        assert!(f.recorder.set_paused(true));
        f.run(30);

        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
        assert_eq!(f.sent(&Command::Rebuild), 0);
    }

    #[test]
    fn the_stand_in_recorder_is_never_asked_for_instant_replay() {
        let mut f = Fixture::new();
        f.wire.borrow_mut().ready = Some(Event::Ready {
            engine: EngineKind::StandIn,
            version: "0.1.0".into(),
            encoders: Vec::new(),
        });

        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        f.run(30);

        assert_eq!(f.replay_commands(), []);
        assert_eq!(f.recorder.replay_state(), ReplayState::Starting);
    }

    // Look back (#89).

    #[test]
    fn the_file_of_a_recording_in_progress_is_known_while_it_runs() {
        let mut f = Fixture::new();
        f.run(1);
        assert_eq!(f.recorder.recording_file(), None);

        f.record();

        let file = f.recorder.recording_file().expect("a recording runs");
        assert_eq!(f.files(), std::slice::from_ref(&file));
        assert!(mp4::facts(&file).unwrap().fragmented, "written in pieces");

        f.recorder.stop();
        assert_eq!(f.recorder.recording_file(), None);
    }

    #[test]
    fn whether_the_app_is_heard_in_the_recording_is_the_recorder_process_s_answer() {
        let mut f = Fixture::new();
        f.record();

        assert!(!f.recorder.hears_the_app());
        f.wire.borrow_mut().app_sound = Some(true);
        assert!(f.recorder.hears_the_app());

        assert_eq!(f.sent(&Command::AppSound), 2);
        // Asking changed nothing about the recording.
        assert_eq!(f.recorder.start_state(f.now), StartState::Started);
        assert_eq!(f.sent(&Command::Stop), 0);
    }

    #[test]
    fn a_recorder_process_that_does_not_answer_is_taken_to_hear_the_app() {
        let mut f = Fixture::new();
        f.record();
        f.wire.borrow_mut().app_sound = None;

        assert!(f.recorder.hears_the_app());
    }

    // Instant replay on disk (#82).

    use crate::replay_disk::testing::FakeRingPc;
    use crate::replay_disk::{KeptIn, rings_in};
    use crate::replay_ring::testing::{FakeGuard, ListingMaker};
    use crate::replay_ring::{self, key_file};

    /// Writes a ring as the recorder process does: twenty made-up seconds
    /// behind the fake guard, sealed at the fixture's time of day.
    fn write_ring(file: &Path, seconds: u32) {
        let key = replay_ring::Key::fresh_for(file, &FakeGuard::default()).unwrap();
        let plan = replay_ring::Plan {
            block: 4096,
            slots: 256,
            seconds,
        };
        let streams = replay_ring::testing::streams();
        let mut writer =
            replay_ring::Writer::create(file, &key, plan, &streams, 1_000_600).unwrap();
        for packet in replay_ring::testing::packets(0, 20, 100) {
            let now = 1_000_600_000 + (packet.dts / 1000) as u64;
            writer.push(&packet, now).unwrap();
        }
        writer.seal(1_000_620_000).unwrap();
    }

    impl Fixture {
        /// A recorder that may keep instant replay on disk, in `rings`
        /// inside the fixture's folder, with the setting saying so.
        fn on_disk() -> Self {
            let mut f = Self::new();
            f.allow_disk(ListingMaker::default());
            f.keep_in(KeptIn::Disk);
            f
        }

        fn rings(&self) -> PathBuf {
            self.ring_folder.path().join("rings")
        }

        fn allow_disk(&mut self, maker: ListingMaker) {
            self.recorder.keep_replay_on_disk(ReplayDisk {
                pc: Box::new(FakeRingPc {
                    folder: Some(self.rings()),
                }),
                guard: std::sync::Arc::new(FakeGuard::default()),
                maker: std::sync::Arc::new(maker),
            });
        }

        fn keep_in(&mut self, kept_in: KeptIn) {
            let mut settings = Settings::default();
            settings.instant_replay.kept_in = kept_in;
            self.recorder.apply_settings(&settings);
        }

        /// Instant replay is kept, in a ring when the fixture allows.
        fn keep(&mut self) {
            self.run(1);
            self.recorder.keep_replay(Some(FIVE_MINUTES), self.now);
            self.run_replay(3);
        }

        /// Waits for the clip being written, as the engine's steps do.
        fn clip_done(&mut self) -> Result<PathBuf, String> {
            for _ in 0..500 {
                if let Some(done) = self.recorder.saved_replay() {
                    return done;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the clip was never settled");
        }

        fn recovered(&mut self) -> Result<PathBuf, String> {
            for _ in 0..500 {
                if let Some(done) = self.recorder.recovered_replay() {
                    return done;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the recovery was never settled");
        }

        fn in_memory_notice(&self) -> bool {
            self.recorder
                .notices()
                .contains(&notices::Notice::InstantReplayInMemory)
        }
    }

    #[test]
    fn instant_replay_on_disk_is_asked_for_with_a_ring_file_of_its_size() {
        let mut f = Fixture::on_disk();

        f.keep();

        let asked = f.replay_commands();
        let [Some(keep)] = asked.as_slice() else {
            panic!("asked {asked:?}");
        };
        let ring = keep.ring.as_ref().expect("a ring is asked for");
        // 920.6 million bytes at the worst (see the test of memory), a
        // quarter more, and 64 MiB: 1 161.4 MiB.
        assert_eq!(ring.megabytes, 1162);
        assert_eq!(ring.file.parent(), Some(f.rings().as_path()));
        assert_eq!(ring.file.extension().unwrap(), "ring");
        // The shorter save is read from the same ring.
        assert_eq!(keep.quick, None);
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
        assert!(!f.in_memory_notice());
    }

    #[test]
    fn with_the_setting_on_memory_no_ring_is_asked_for() {
        let mut f = Fixture::on_disk();
        f.keep_in(KeptIn::Memory);

        f.keep();

        let asked = f.replay_commands();
        assert!(matches!(asked.as_slice(), [Some(keep)] if keep.ring.is_none()));
        assert!(!f.in_memory_notice());
        assert!(!f.rings().exists());
    }

    #[test]
    fn without_a_place_for_the_ring_instant_replay_is_kept_in_memory_with_a_notice() {
        let mut f = Fixture::new();
        f.recorder.keep_replay_on_disk(ReplayDisk {
            pc: Box::new(FakeRingPc { folder: None }),
            guard: std::sync::Arc::new(FakeGuard::default()),
            maker: std::sync::Arc::new(ListingMaker::default()),
        });
        f.keep_in(KeptIn::Disk);

        f.keep();

        let asked = f.replay_commands();
        assert!(matches!(asked.as_slice(), [Some(keep)] if keep.ring.is_none()));
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
        assert!(f.in_memory_notice());
    }

    #[test]
    fn a_ring_the_process_cannot_make_falls_back_to_memory_for_the_run() {
        let mut f = Fixture::on_disk();
        f.wire.borrow_mut().ring_fails = Some("the ring file could not be made: the disk is full");

        f.keep();

        // Asked with a ring, then at once without.
        let asked = f.replay_commands();
        let [Some(first), Some(second)] = asked.as_slice() else {
            panic!("asked {asked:?}");
        };
        assert!(first.ring.is_some() && second.ring.is_none());
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
        assert!(f.in_memory_notice());
        assert_eq!(rings_in(&[f.rings()]), [] as [PathBuf; 0]);

        // And it stays in memory when asked afresh in this run.
        f.recorder.keep_replay(None, f.now);
        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        f.run_replay(2);
        assert!(
            f.replay_commands()
                .last()
                .unwrap()
                .as_ref()
                .unwrap()
                .ring
                .is_none()
        );
    }

    #[test]
    fn a_ring_that_fails_while_kept_falls_back_to_memory_with_a_notice() {
        let mut f = Fixture::on_disk();
        f.keep();
        assert!(!f.in_memory_notice());

        // The process drops the ring and says so.
        let ring = f.wire.borrow_mut().ring.take().unwrap();
        crate::replay_disk::remove_ring(&ring);
        f.wire
            .borrow_mut()
            .notices
            .push_back(Notice::Event(Event::ReplayRingFailed {
                reason: "writing the ring file fell 512 MB behind".into(),
            }));
        f.run_replay(3);

        let asked = f.replay_commands();
        assert!(asked.last().unwrap().as_ref().unwrap().ring.is_none());
        assert!(matches!(
            f.recorder.replay_state(),
            ReplayState::Keeping { .. }
        ));
        assert!(f.in_memory_notice());
    }

    #[test]
    fn choosing_disk_again_tries_the_ring_again() {
        let mut f = Fixture::on_disk();
        f.wire.borrow_mut().ring_fails = Some("the disk is full");
        f.keep();
        assert!(f.in_memory_notice());
        f.wire.borrow_mut().ring_fails = None;

        f.keep_in(KeptIn::Memory);
        f.keep_in(KeptIn::Disk);
        f.run_replay(3);

        assert!(
            f.replay_commands()
                .last()
                .unwrap()
                .as_ref()
                .unwrap()
                .ring
                .is_some()
        );
        assert!(!f.in_memory_notice());
    }

    #[test]
    fn a_clip_is_read_out_of_the_ring_by_the_app() {
        let mut f = Fixture::on_disk();
        f.keep();
        let clip = f.clip();

        assert_eq!(f.recorder.save_replay(&clip, false), Ok(()));

        assert_eq!(f.sent(&Command::SealReplay), 1);
        assert_eq!(f.clip_done(), Ok(clip.clone()));
        // Both streams and the twenty seconds the ring holds, from the
        // first key picture: 200 pictures and their sound.
        let listing = fs::read_to_string(&clip).unwrap();
        let lines: Vec<&str> = listing.lines().collect();
        assert_eq!(lines[..3], ["stream h264", "stream aac", "0 0 100 key"]);
        assert_eq!(lines.len(), 2 + 400);
        // Told once, and the next save is free to start.
        assert_eq!(f.recorder.saved_replay(), None);
    }

    #[test]
    fn a_clip_that_cannot_be_written_from_the_ring_says_why_and_leaves_no_file() {
        let mut f = Fixture::new();
        f.allow_disk(ListingMaker { fails: true });
        f.keep_in(KeptIn::Disk);
        f.keep();

        f.recorder.save_replay(&f.clip(), false).unwrap();

        assert_eq!(
            f.clip_done(),
            Err("The clip could not be written: the maker failed.".into())
        );
        assert!(!f.clip().exists());
    }

    #[test]
    fn the_ring_is_removed_when_instant_replay_stops_and_when_the_app_ends() {
        let mut f = Fixture::on_disk();
        f.keep();
        let ring = f.wire.borrow().ring.clone().unwrap();
        assert!(ring.exists());

        f.recorder.keep_replay(None, f.now);

        assert!(!ring.exists() && !key_file(&ring).exists());

        // Kept again, and the app ends in good order.
        f.recorder.keep_replay(Some(FIVE_MINUTES), f.now);
        f.run_replay(3);
        let ring = f.wire.borrow().ring.clone().unwrap();
        assert!(ring.exists());
        let folder = f.rings();
        drop(f.recorder);
        assert_eq!(rings_in(&[folder]), [] as [PathBuf; 0]);
    }

    #[test]
    fn a_ring_left_by_an_earlier_run_is_told_once_and_becomes_a_video() {
        let mut f = Fixture::on_disk();
        fs::create_dir_all(f.rings()).unwrap();
        let ring = f.rings().join("replay-1-0.ring");
        write_ring(&ring, 300);

        let leftovers = f.recorder.leftover_replays();

        assert_eq!(
            leftovers,
            [crate::recorder::LeftoverReplay {
                ring: ring.clone(),
                stopped_at: 1_000_620,
                seconds: 300,
            }]
        );
        assert_eq!(f.recorder.leftover_replays(), []);

        let file = f.folder.path().join(".clip-recovered.mp4");
        f.recorder.recover_replay(&leftovers[0], &file);

        assert_eq!(f.recovered(), Ok(file.clone()));
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 2 + 400);
        // The ring is gone once it was read.
        assert!(!ring.exists() && !key_file(&ring).exists());
    }

    #[test]
    fn a_leftover_ring_that_cannot_be_read_is_removed_without_a_word() {
        let mut f = Fixture::on_disk();
        fs::create_dir_all(f.rings()).unwrap();
        // One without its key, one that is no ring, and a key alone.
        let keyless = f.rings().join("replay-1-0.ring");
        write_ring(&keyless, 300);
        fs::remove_file(key_file(&keyless)).unwrap();
        let no_ring = f.rings().join("replay-2-0.ring");
        fs::write(&no_ring, b"not a ring").unwrap();
        fs::write(f.rings().join("replay-3-0.key"), b"key").unwrap();

        assert_eq!(f.recorder.leftover_replays(), []);

        assert_eq!(fs::read_dir(f.rings()).unwrap().count(), 0);
    }

    #[test]
    fn a_ring_whose_process_died_is_a_leftover_and_the_ring_in_use_is_not() {
        let mut f = Fixture::on_disk();
        f.keep();
        let ring = f.wire.borrow().ring.clone().unwrap();
        // The ring in use is nobody's leftover.
        assert_eq!(f.recorder.leftover_replays(), []);

        f.wire.borrow_mut().ring = None;
        f.process_dies();
        f.run(1);

        let leftovers = f.recorder.leftover_replays();
        assert_eq!(leftovers.len(), 1);
        assert_eq!(leftovers[0].ring, ring);

        f.recorder.discard_replay(&leftovers[0]);
        assert!(!ring.exists() && !key_file(&ring).exists());
    }

    #[test]
    fn a_recorder_that_may_not_keep_on_disk_never_asks_for_a_ring() {
        // Today's fixtures: the setting says disk, and nothing lets it.
        let mut f = Fixture::new();
        f.keep_in(KeptIn::Disk);

        f.keep();

        assert!(
            f.replay_commands()
                .iter()
                .flatten()
                .all(|keep| keep.ring.is_none())
        );
        assert!(!f.in_memory_notice());
        assert_eq!(f.recorder.leftover_replays(), []);
    }

    // Look back (#89) beside instant replay on disk (#82): what the
    // look-back window shows is fetched as a clip is, in either mode.

    #[test]
    fn what_look_back_fetches_from_memory_is_written_by_the_recorder_process() {
        let mut f = Fixture::new();
        f.keep_in(KeptIn::Memory);
        f.keep();
        let file = f.folder.path().join("look-back-1-1.mp4");

        assert_eq!(f.recorder.save_replay(&file, false), Ok(()));

        let save = Command::SaveReplay {
            file: file.clone(),
            quick: false,
        };
        assert_eq!(f.sent(&save), 1);
        assert_eq!(f.sent(&Command::SealReplay), 0);
        assert_eq!(f.clip_done(), Ok(file));
    }

    #[test]
    fn what_look_back_fetches_from_disk_is_read_out_of_the_ring_which_goes_on() {
        let mut f = Fixture::on_disk();
        f.keep();
        let rings = rings_in(&[f.rings()]);
        assert_eq!(rings.len(), 1);
        let file = f.folder.path().join("look-back-1-1.mp4");

        assert_eq!(f.recorder.save_replay(&file, false), Ok(()));

        assert_eq!(f.sent(&Command::SealReplay), 1);
        assert_eq!(f.clip_done(), Ok(file.clone()));
        assert!(fs::metadata(&file).unwrap().len() > 0);
        // The recorder process was never asked to write the file itself,
        // and the ring is kept on: looking back is no save.
        let saves = f
            .wire
            .borrow()
            .sent
            .iter()
            .any(|sent| matches!(sent, Command::SaveReplay { .. }));
        assert!(!saves);
        assert_eq!(rings_in(&[f.rings()]), rings);
        assert!(!f.in_memory_notice());
    }
}
